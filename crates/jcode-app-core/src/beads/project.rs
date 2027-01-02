use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn resolve(cwd: &Path, initialize: bool) -> Result<Option<PathBuf>> {
    resolve_with(cwd, initialize, super::bd)
}

fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return false;
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let root = [letter as u16, 58, 92, 0];
        // SAFETY: root is a NUL-terminated UTF-16 drive root.
        path.is_absolute() && matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
    }
    #[cfg(not(windows))]
    {
        path.is_absolute() && !path.as_os_str().as_encoded_bytes().starts_with(b"//")
    }
}

fn git(cwd: &Path, args: &[&str]) -> Result<Option<String>> {
    let out = Command::new("git")
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8(out.stdout)?))
}

fn resolve_with(
    cwd: &Path,
    initialize: bool,
    bd: impl FnOnce(&Path, &[&str]) -> Result<String>,
) -> Result<Option<PathBuf>> {
    if !local(cwd) || !cwd.is_dir() {
        return Ok(None);
    }
    let cwd = cwd.canonicalize()?;
    if !local(&cwd) {
        return Ok(None);
    }
    let Some(paths) = git(
        &cwd,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )?
    else {
        return Ok(None);
    };
    let mut lines = paths.lines();
    let (Some(top), Some(common), None) = (lines.next(), lines.next(), lines.next()) else {
        return Ok(None);
    };
    if !local(Path::new(top)) || !local(Path::new(common)) {
        return Ok(None);
    }
    let top = Path::new(top).canonicalize()?;
    let common = Path::new(common).canonicalize()?;
    if !local(&top) || !local(&common) || !cwd.starts_with(&top) {
        return Ok(None);
    }
    // Never search above the innermost Git checkout for a beads workspace.
    for dir in cwd.ancestors().take_while(|p| *p != top) {
        if dir.join(".git").try_exists()? {
            return Ok(None);
        }
        if existing(dir)? {
            return Ok(Some(dir.to_owned()));
        }
    }
    let main = if top.join(".git") == common {
        top
    } else {
        let Some(list) = git(&cwd, &["worktree", "list", "--porcelain", "-z"])? else {
            return Ok(None);
        };
        let Some(first) = list
            .split('\0')
            .next()
            .and_then(|s| s.strip_prefix("worktree "))
        else {
            return Ok(None);
        };
        if !local(Path::new(first)) {
            return Ok(None);
        }
        let root = Path::new(first).canonicalize()?;
        if !local(&root) || root.join(".git") != common {
            return Ok(None);
        }
        root
    };
    let lock_path = common.join("jcode-beads-init.lock");
    if existing(&main)? {
        // A concurrent init may have created the directory but not finished yet.
        if lock_path.try_exists()? {
            let guard = fs::File::open(&lock_path)?;
            guard.lock_shared()?;
            return Ok(existing(&main)?.then_some(main));
        }
        return Ok(Some(main));
    }
    if !initialize {
        return Ok(None);
    }

    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.lock()?;
    if !existing(&main)? {
        let exclude = common.join("info/exclude");
        let before = match fs::read(&exclude) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let result = bd(
            &main,
            &[
                "init",
                "--stealth",
                "--skip-hooks",
                "--skip-agents",
                "--no-adopt",
            ],
        );
        trim_stealth_exclude(&exclude, &before);
        result.context("bd init failed")?;
        ensure!(
            existing(&main)?,
            "bd init did not create a local .beads directory"
        );
    }
    Ok(Some(main))
}

fn existing(root: &Path) -> Result<bool> {
    let path = root.join(".beads");
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_dir() && path.canonicalize()? == path && !path.join("redirect").try_exists()?,
        "untrusted beads location: {}",
        path.display()
    );
    Ok(true)
}

fn trim_stealth_exclude(path: &Path, before: &[u8]) {
    let Ok(after) = fs::read(path) else { return };
    let Some(added) = after.strip_prefix(before) else {
        return;
    };
    use std::io::{Seek, SeekFrom, Write};

    const STEALTH: &[u8] = b"# Beads stealth mode (added by bd init --stealth)";
    const DOLT: &[u8] =
        b"# Beads: Dolt files kept local via .git/info/exclude (stealth / no-git-ops)";

    // Only rewrite bd's appended sections. Keep unrelated lines byte-for-byte.
    let mut section = None;
    let mut narrowed = Vec::new();
    for raw in added.split_inclusive(|&b| b == b'\n') {
        let line = raw.strip_suffix(b"\n").unwrap_or(raw);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let replacement: &[u8] = match (section, line) {
            (_, STEALTH | DOLT) => {
                section = Some(line);
                line
            }
            (_, b"" | [b'#', ..]) => {
                section = None;
                line
            }
            (Some(STEALTH), b".beads/") => b"/.beads/",
            (Some(STEALTH), b".claude/settings.local.json") => continue,
            (Some(DOLT), b".dolt/") => b"/.dolt/",
            (Some(DOLT), b".beads-credential-key") => b"/.beads-credential-key",
            (Some(DOLT), b"*.gate.lock*") => b"/.beads.gate.lock",
            (Some(DOLT), b"*.db" | b".beads/proxieddb/") => continue,
            _ => line,
        };
        narrowed.extend_from_slice(replacement);
        narrowed.extend_from_slice(&raw[line.len()..]);
    }
    if narrowed == added {
        return;
    }
    if let Ok(mut file) = fs::File::options().write(true).open(path) {
        if file.seek(SeekFrom::Start(before.len() as u64)).is_ok()
            && file.write_all(&narrowed).is_ok()
        {
            let _ = file.set_len((before.len() + narrowed.len()) as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_git(root: &Path, args: &[&str]) {
        let mut git = Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            git.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let out = git
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("no-config"))
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=no-hooks",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn trim_only_new_bd_rules() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("exclude");
        let before = b"# \xff\r\n*.db\r\n*.gate.lock*\r\n.beads/\r\n";
        let stealth = "\n# Beads stealth mode (added by bd init --stealth)\n";
        let dolt =
            "\n# Beads: Dolt files kept local via .git/info/exclude (stealth / no-git-ops)\n";
        let added = format!(
            "{stealth}.beads/\n.claude/settings.local.json\n\
             {dolt}.dolt/\n*.db\n.beads-credential-key\n.beads/proxieddb/\n*.gate.lock*\n"
        );
        let expected = format!(
            "{stealth}/.beads/\n{dolt}/.dolt/\n/.beads-credential-key\n/.beads.gate.lock\n"
        );
        fs::write(&path, [before.as_slice(), added.as_bytes()].concat())?;
        trim_stealth_exclude(&path, before);
        assert_eq!(
            fs::read(&path)?,
            [before.as_slice(), expected.as_bytes()].concat()
        );
        Ok(())
    }

    #[test]
    fn trim_preserves_unknown_rules_and_changed_prefix() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("exclude");
        let header =
            "# Beads: Dolt files kept local via .git/info/exclude (stealth / no-git-ops)\r\n";
        let tail = "# user rules\r\n*.db\r\n*.gate.lock*";
        let contents = format!("user\r\n{header}*.db\r\n*.dbx\r\n*.gate.lock*\r\n{tail}");
        fs::write(&path, &contents)?;
        trim_stealth_exclude(&path, b"old\r\n");
        assert_eq!(fs::read_to_string(&path)?, contents);
        trim_stealth_exclude(&path, b"user\r\n");
        assert_eq!(
            fs::read_to_string(&path)?,
            format!("user\r\n{header}*.dbx\r\n/.beads.gate.lock\r\n{tail}")
        );
        Ok(())
    }

    #[test]
    fn discovery_stops_at_git_boundary() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let discover = |dir: &Path| resolve_with(dir, false, |_, _| panic!("unexpected init"));
        assert!(!local(Path::new("//server/share")));
        assert!(!local(Path::new("ssh://host/repo")));
        fs::create_dir(root.join(".beads"))?;
        assert_eq!(discover(&root)?, None);
        fixture_git(&root, &["init", "--template="]);
        let nested = root.join("nested");
        fs::create_dir(&nested)?;
        assert_eq!(discover(&nested)?, Some(root.clone()));
        fixture_git(&nested, &["init", "--template="]);
        assert_eq!(discover(&nested)?, None);
        assert!(!nested.join(".git/jcode-beads-init.lock").exists());
        let sub = nested.join("sub");
        fs::create_dir_all(sub.join(".beads"))?;
        assert_eq!(discover(&sub)?, Some(sub.clone()));
        fs::write(sub.join(".beads/redirect"), "../../.beads")?;
        assert!(discover(&sub).is_err());
        Ok(())
    }

    #[test]
    fn concurrent_worktrees_initialize_main_once() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().canonicalize()?.join("main repo");
        fs::create_dir(&main)?;
        fixture_git(&main, &["init", "--template="]);
        fixture_git(&main, &["commit", "--allow-empty", "-m", "initial"]);
        fixture_git(&main, &["worktree", "add", "--detach", "../linked"]);
        let linked = tmp.path().join("linked");
        let exclude = main.join(".git/info/exclude");
        fs::create_dir_all(exclude.parent().unwrap())?;
        fs::write(&exclude, "user-rule\n")?;
        let calls = AtomicUsize::new(0);
        let init = |dir: &Path, args: &[&str]| {
            assert_eq!(dir, main);
            assert_eq!(
                args,
                [
                    "init",
                    "--stealth",
                    "--skip-hooks",
                    "--skip-agents",
                    "--no-adopt"
                ]
            );
            calls.fetch_add(1, Ordering::SeqCst);
            fs::create_dir(dir.join(".beads"))?;
            fs::write(
                &exclude,
                "user-rule\n\n# Beads stealth mode (added by bd init --stealth)\n.beads/\n.claude/settings.local.json\n",
            )?;
            Ok(String::new())
        };
        std::thread::scope(|scope| {
            let other = scope.spawn(|| resolve_with(&linked, true, init));
            assert_eq!(resolve_with(&main, true, init).unwrap(), Some(main.clone()));
            assert_eq!(other.join().unwrap().unwrap(), Some(main.clone()));
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!linked.join(".beads").exists());
        assert_eq!(
            fs::read_to_string(exclude)?,
            "user-rule\n\n# Beads stealth mode (added by bd init --stealth)\n/.beads/\n"
        );
        Ok(())
    }
}
