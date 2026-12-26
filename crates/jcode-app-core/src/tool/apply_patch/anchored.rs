use super::{ApplyPatchInput, ToolContext, ToolOutput, generate_diff_summary, publish_file_touch};
use crate::tool::{
    config_edit_notice,
    edit::anchored::{self, Operation},
    edit_stats, file_diff, file_lock,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::path::{Path, PathBuf};
use tokio::fs;

#[derive(Debug)]
enum Action {
    Edit(Vec<Operation>),
    New(String),
    Move(String),
    Remove,
}

pub(super) fn recognizes(text: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|word| matches!(word, "file" | "move" | "new" | "remove"))
}

fn parse(text: &str) -> Result<Vec<(String, Action)>> {
    let mut input = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .peekable();
    let mut sections = Vec::new();
    while let Some((number, line)) = input.next() {
        let (verb, path) = line
            .trim()
            .split_once(' ')
            .context("expected file, new, move or remove and a path")?;
        let mut path = path.trim();
        let action = match verb {
            "file" => {
                let mut ops = Vec::new();
                while let Some(&(_, header)) = input.peek() {
                    if recognizes(header) {
                        break;
                    }
                    input.next();
                    let (kind, range) = header
                        .trim()
                        .split_once(' ')
                        .context("expected replace, insert or delete and an anchor")?;
                    let range = range.trim();
                    let (start, end) = range
                        .split_once("..")
                        .map_or((range, None), |(a, b)| (a, Some(b)));
                    ensure!(
                        !start.is_empty()
                            && !range.contains(char::is_whitespace)
                            && !range.contains(':')
                            && end.is_none_or(|b| !b.is_empty() && !b.contains("..")),
                        "invalid anchor range {range}"
                    );
                    let mut lines = Vec::new();
                    while let Some((_, row)) = input.next_if(|(_, line)| line.starts_with('+')) {
                        lines.push(&row[1..]);
                    }
                    ensure!(
                        if kind == "delete" {
                            lines.is_empty()
                        } else {
                            !lines.is_empty()
                        },
                        "{kind}: replace/insert require + lines, delete accepts none"
                    );
                    let op = match kind {
                        "replace" => {
                            json!({"op":"replace","anchor_start":start,"anchor_end":end,"lines":lines})
                        }
                        "delete" => json!({"op":"del","anchor_start":start,"anchor_end":end}),
                        "insert" if end.is_none() => {
                            json!({"op":"ins","anchor_after":start,"lines":lines})
                        }
                        _ => bail!("invalid hunk: {header}"),
                    };
                    ops.push(serde_json::from_value(op)?);
                }
                ensure!(!ops.is_empty(), "{path}: missing hunks");
                Action::Edit(ops)
            }
            "new" => {
                let mut content = String::new();
                while let Some((_, row)) = input.next_if(|(_, line)| line.starts_with('+')) {
                    content.push_str(&row[1..]);
                    content.push('\n');
                }
                Action::New(content)
            }
            "move" => {
                let (from, to) = path
                    .split_once(" -> ")
                    .context("expected move <from> -> <to>")?;
                ensure!(
                    !to.trim().is_empty() && !to.contains(" -> "),
                    "invalid move destination"
                );
                path = from.trim();
                Action::Move(to.trim().into())
            }
            "remove" => Action::Remove,
            _ => bail!("invalid section at line {}: {line}", number + 1),
        };
        ensure!(!path.is_empty(), "missing path at line {}", number + 1);
        sections.push((path.into(), action));
    }
    ensure!(!sections.is_empty(), "empty patch");
    Ok(sections)
}

struct Prepared {
    name: String,
    path: PathBuf,
    destination: Option<(String, PathBuf)>,
    old: Option<String>,
    new: Option<String>,
}

fn path_key(path: &Path) -> Result<PathBuf> {
    // Resolve the existing prefix even when creating nested directories.
    let mut missing = Vec::new();
    let mut current = path;
    while !current.try_exists()? {
        missing.push(current.file_name().context("invalid path component")?);
        current = current.parent().context("missing parent")?;
    }
    ensure!(
        missing.is_empty() || current.is_dir(),
        "{} is not a directory",
        current.display()
    );
    let mut key = current.canonicalize()?;
    key.extend(missing.into_iter().rev());
    #[cfg(windows)]
    let key = PathBuf::from(key.to_string_lossy().to_lowercase());
    Ok(key)
}

fn check_absent(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => bail!("{} already exists", path.display()),
    }
}

impl Prepared {
    async fn verify(&self) -> Result<()> {
        if let Some(old) = &self.old {
            ensure!(
                fs::read_to_string(&self.path).await? == *old,
                "[E_RANGE_STALE] {} changed during patch preflight",
                self.name
            );
        } else {
            check_absent(&self.path)?;
        }
        if let Some((_, dest)) = &self.destination {
            check_absent(dest)?;
        }
        Ok(())
    }

    async fn commit(&self) -> Result<&'static str> {
        self.verify().await?;
        if let Some((_, dest)) = &self.destination {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).await?;
            }
            fs::rename(&self.path, dest).await?;
            Ok("moved")
        } else if let Some(new) = &self.new {
            if self.old.is_none() {
                use tokio::io::AsyncWriteExt;
                if let Some(parent) = self.path.parent() {
                    fs::create_dir_all(parent).await?;
                }
                let mut file = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&self.path)
                    .await?;
                file.write_all(new.as_bytes()).await?;
                file.flush().await?;
                Ok("created")
            } else {
                fs::write(&self.path, new).await?;
                Ok("modified")
            }
        } else {
            fs::remove_file(&self.path).await?;
            Ok("deleted")
        }
    }
}

pub(super) async fn execute(params: ApplyPatchInput, ctx: ToolContext) -> Result<ToolOutput> {
    let sections = parse(&params.patch_text)?;
    let base = std::env::current_dir()?;
    let resolve = |name: &str| base.join(ctx.resolve_path(Path::new(name)));
    let mut paths = Vec::new();
    for (name, action) in &sections {
        paths.push(resolve(name));
        if let Action::Move(dest) = action {
            paths.push(resolve(dest));
        }
    }
    let _locks = file_lock::lock_all(paths.clone()).await;
    let risk = jcode_command_risk::RiskContext::from_env(ctx.working_dir.clone());
    let mut seen = std::collections::HashSet::new();
    for path in &paths {
        let key = path_key(path)?;
        ensure!(
            !jcode_command_risk::is_catastrophic_target(path, &risk)
                && !jcode_command_risk::is_catastrophic_target(&key, &risk),
            "{}: protected path",
            path.display()
        );
        ensure!(seen.insert(key), "duplicate patch path: {}", path.display());
    }
    for key in &seen {
        ensure!(
            !key.ancestors().skip(1).any(|parent| seen.contains(parent)),
            "conflicting file and directory paths: {}",
            key.display()
        );
    }
    let mut prepared = Vec::new();
    for (name, action) in sections {
        let path = resolve(&name);
        let old = if matches!(action, Action::New(_)) {
            check_absent(&path)?;
            None
        } else {
            ensure!(
                path.symlink_metadata()?.is_file(),
                "{name}: expected a regular file"
            );
            Some(fs::read_to_string(&path).await?)
        };
        let mut destination = None;
        let new = match action {
            Action::New(text) => Some(text),
            Action::Remove => None,
            Action::Move(dest) => {
                destination = Some((dest.clone(), resolve(&dest)));
                old.clone()
            }
            Action::Edit(ops) => Some(anchored::apply(
                &ctx.session_id,
                &path,
                old.as_deref().unwrap_or_default(),
                &ops,
                &mut Vec::new(),
            )?),
        };
        prepared.push(Prepared {
            name,
            path,
            destination,
            old,
            new,
        });
    }
    for file in &prepared {
        file.verify().await?;
    }
    let watch = config_edit_notice::ConfigEditWatch::begin();
    let mut body = String::new();
    let mut unified = String::new();
    for (index, file) in prepared.iter().enumerate() {
        let verb = file.commit().await.with_context(|| {
            format!(
                "{}: commit failed after {index} completed sections; reread affected files",
                file.name
            )
        })?;
        let old = file.old.as_deref().unwrap_or_default();
        let new = file.new.as_deref().unwrap_or_default();
        let (name, path) = file
            .destination
            .as_ref()
            .map_or((&file.name, &file.path), |(name, path)| (name, path));
        edit_stats::record(&ctx, old, new, false).await;
        let diff = generate_diff_summary(old, new);
        let delta = edit_stats::line_delta(old, new);
        publish_file_touch(
            &ctx,
            &file.path,
            &file.name,
            verb,
            &diff,
            delta,
            params.intent.as_deref(),
        );
        body.push_str(&format!("✓ {}: {verb}", file.name));
        if file.destination.is_some() {
            publish_file_touch(
                &ctx,
                path,
                name,
                verb,
                &diff,
                delta,
                params.intent.as_deref(),
            );
            body.push_str(&format!(" -> {name}"));
        }
        unified.push_str(&file_diff::unified(
            if file.old.is_none() {
                "/dev/null"
            } else {
                &file.name
            },
            if file.new.is_none() {
                "/dev/null"
            } else {
                name
            },
            old,
            new,
        ));
        anchored::append_anchors(
            &mut body,
            &ctx.session_id,
            path,
            if file.destination.is_some() { "" } else { old },
            new,
        );
        body.push('\n');
    }
    watch.finish(&mut body);
    let title = if prepared.len() == 1 {
        prepared[0].name.clone()
    } else {
        format!("{} files", prepared.len())
    };
    Ok(file_diff::attach(
        ToolOutput::new(body).with_title(title),
        unified,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{ToolExecutionMode, hashline};

    fn context(dir: &Path) -> ToolContext {
        ToolContext {
            session_id: "anchored-patch".into(),
            message_id: "m".into(),
            tool_call_id: "c".into(),
            working_dir: Some(dir.to_owned()),
            stdin_request_tx: None,
            graceful_shutdown_signal: None,
            execution_mode: ToolExecutionMode::Direct,
        }
    }

    fn input(text: &str) -> ApplyPatchInput {
        ApplyPatchInput {
            patch_text: text.into(),
            intent: None,
        }
    }

    #[test]
    fn malformed_sections_are_rejected() {
        for text in [
            "file f",
            "file f\ninsert a..b\n+x",
            "file f\ndelete a\n+x",
            "file f\nreplace a",
            "move a",
            "remove f\n+x",
            "new a\nmissing plus",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[tokio::test]
    async fn preflight_rejects_late_failures_before_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a"), "old\n").await.unwrap();
        for tail in [
            "file a\ndelete stale",
            "move a -> b",
            "new b/c\n+x",
            "new a\n+x",
            "remove missing",
        ] {
            let patch = format!("new b\n+created\n{tail}");
            assert!(
                execute(input(&patch), context(root)).await.is_err(),
                "{tail}"
            );
            assert!(!root.join("b").exists());
            assert_eq!(fs::read_to_string(root.join("a")).await.unwrap(), "old\n");
        }
    }

    #[tokio::test]
    async fn all_section_types_and_original_snapshot_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text = "alpha\r\nbeta\r\nend";
        let ctx = context(root);
        for name in ["a", "b", "c"] {
            fs::write(root.join(name), text).await.unwrap();
        }
        let keys = hashline::serve_many(&ctx.session_id, &root.join("a"), text, &[0, 1, 2]);
        let patch = format!(
            "file a\nreplace {}..{}\n+  first\ninsert {}\n+second\ndelete {}\n\nnew d\n+new\n+\nmove b -> sub/moved\nremove c",
            keys[0], keys[1], keys[1], keys[2]
        );
        execute(input(&patch), ctx).await.unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a")).await.unwrap(),
            "  first\r\nsecond\r\n"
        );
        assert_eq!(fs::read_to_string(root.join("d")).await.unwrap(), "new\n\n");
        assert_eq!(
            fs::read_to_string(root.join("sub/moved")).await.unwrap(),
            text
        );
        assert!(!root.join("b").exists() && !root.join("c").exists());
    }
}
