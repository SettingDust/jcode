use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const LIMIT: usize = 50 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Preview {
    Direct,
    Running,
    Finished,
}

impl Preview {
    pub(super) fn for_task(running: bool, waiting: bool) -> Self {
        if running {
            Self::Running
        } else if waiting {
            Self::Finished
        } else {
            Self::Direct
        }
    }

    fn bytes(self) -> usize {
        match self {
            Self::Direct => LIMIT,
            Self::Running => 8 * 1024,
            Self::Finished => 16 * 1024,
        }
    }
}
const MAX_LINES: usize = 2000;
const MAX_FILE: usize = 100 * 1024 * 1024;
const RETENTION: Duration = Duration::from_secs(7 * 86400);

const PARTIAL: &str = "[earlier output truncated]";

pub(super) fn oversized(text: &str, mode: Preview) -> bool {
    text.len() > mode.bytes() || text.starts_with(PARTIAL) || text.lines().nth(MAX_LINES).is_some()
}

// Reuse a task's own log when one exists. A running PTY only has a snapshot.
pub(super) async fn preview(
    text: String,
    meta: &mut Value,
    existing: Option<PathBuf>,
    mode: Preview,
) -> String {
    if !oversized(&text, mode) {
        return text;
    }
    let saved = match existing {
        Some(path) => std::path::absolute(path).map_err(anyhow::Error::from),
        None if text.len() > MAX_FILE => Err(anyhow::anyhow!("output exceeds 100 MiB file limit")),
        None => {
            let root = crate::storage::jcode_dir();
            let data = std::sync::Arc::new(text);
            let copy = data.clone();
            let result =
                tokio::task::spawn_blocking(move || save(&root?.join("tool-output"), &copy))
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
            return render(&data, meta, result, None, mode);
        }
    };
    render(&text, meta, saved, None, mode)
}

pub(super) fn render(
    text: &str,
    meta: &mut Value,
    saved: anyhow::Result<PathBuf>,
    tail: Option<usize>,
    mode: Preview,
) -> String {
    let total = text.len();
    let lines = text.lines().count();
    let partial = text.starts_with(PARTIAL);
    let label = if partial {
        meta["capture_truncated"] = json!(true);
        "Partial capture"
    } else if mode == Preview::Running {
        "Running snapshot"
    } else {
        "Full output"
    };
    let location = match saved {
        Ok(path) => {
            meta["output_file"] = json!(path.to_string_lossy());
            format!(
                "{label}: {} (read with start_line and limit)",
                path.display()
            )
        }
        Err(error) => {
            meta["output_file_error"] = json!(error.to_string());
            format!("Output file unavailable: {error}")
        }
    };
    let notice = |n| {
        format!(
            "\n\n[Output truncated: {n} bytes omitted of {total} bytes, {lines} lines total. {location}]\n\n"
        )
    };
    let budget = mode.bytes().saturating_sub(notice(total).len());
    let head_limit = if tail.is_some() {
        0
    } else {
        match mode {
            Preview::Direct => 20 * 1024,
            Preview::Running => 3 * 1024,
            Preview::Finished => 6 * 1024,
        }
        .min(budget)
    };
    let prefix = &text[..text.floor_char_boundary(head_limit)];
    let head = match prefix.match_indices('\n').nth(499) {
        Some((i, _)) => &prefix[..=i],
        None => prefix,
    };
    let suffix = &text[text
        .ceil_char_boundary(total.saturating_sub(budget - head.len()))
        .max(head.len())..];
    let keep = tail.unwrap_or(1500).min(MAX_LINES);
    let end = if keep == 0 {
        ""
    } else if let Some((i, _)) = suffix
        .strip_suffix('\n')
        .unwrap_or(suffix)
        .rmatch_indices('\n')
        .nth(keep - 1)
    {
        &suffix[i + 1..]
    } else {
        suffix
    };
    let shown = head.len() + end.len();
    meta["truncated"] = json!(true);
    meta["total_bytes"] = json!(total);
    meta["total_lines"] = json!(lines);
    meta["preview_bytes"] = json!(shown);
    let mut message = notice(total - shown);
    if message.len() > mode.bytes() {
        message = "[Output truncated. File information too long to display.]".into();
    }
    format!("{head}{message}{end}")
}

fn save(dir: &Path, text: &str) -> anyhow::Result<PathBuf> {
    let dir = std::path::absolute(dir)?;
    fs::create_dir_all(&dir)?;
    anyhow::ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "invalid output directory"
    );
    let path = dir.join(format!("tool-{}.log", uuid::Uuid::new_v4().simple()));
    crate::storage::write_text_secret(&path, text)?;
    // Avoid rescanning a long session's entire history on each snapshot.
    static LAST_SWEEP: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if let Ok(mut last) = LAST_SWEEP.try_lock()
        && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600))
    {
        *last = Some(std::time::Instant::now());
        drop(last);
        cleanup(&dir);
    }
    Ok(path)
}

fn cleanup(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix("tool-"))
            .and_then(|n| n.strip_suffix(".log"))
            && id.len() == 32
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && let Ok(m) = entry.metadata()
            && m.is_file()
            && m.modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > RETENTION)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn per_action_byte_limits_include_notice() {
        for (running, waiting, cap) in [
            (false, false, 51200),
            (true, false, 8192),
            (true, true, 8192),
            (false, true, 16384),
        ] {
            let mode = Preview::for_task(running, waiting);
            assert!(!oversized(&"a".repeat(cap), mode));
            let text = format!("{}尾", "a".repeat(cap - 2));
            assert!(oversized(&text, mode));
            let mut meta = json!({});
            let result = render(
                &text,
                &mut meta,
                Ok("task.log".into()),
                waiting.then_some(40),
                mode,
            );
            assert!(result.len() <= cap && result.ends_with('尾'));
            assert_eq!(result.contains("Running snapshot"), running);
            assert_eq!(result.starts_with('a'), !waiting);
        }
    }
    #[test]
    fn saved_utf8_and_long_path() {
        let d = tempfile::tempdir().unwrap();
        let text = format!("HEAD{}MIDDLE{}TAIL", "界".repeat(16000), "😀".repeat(10000));
        let mut meta = json!({});
        let p = render(
            &text,
            &mut meta,
            save(&d.path().join("long".repeat(25)), &text),
            None,
            Preview::Direct,
        );
        assert!(
            p.len() <= LIMIT
                && p.starts_with("HEAD")
                && p.ends_with("TAIL")
                && !p.contains("MIDDLE")
        );
        assert_eq!(
            fs::read_to_string(meta["output_file"].as_str().unwrap()).unwrap(),
            text
        );
    }
    #[test]
    fn line_limit_and_write_error() {
        assert!(!oversized(&"x".repeat(LIMIT), Preview::Direct));
        assert!(!oversized(&"a\n".repeat(MAX_LINES), Preview::Direct));
        let text = "a\n".repeat(MAX_LINES + 1);
        assert!(oversized(&text, Preview::Direct));
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut meta = json!({});
        let p = render(
            &text,
            &mut meta,
            save(f.path(), &text),
            None,
            Preview::Direct,
        );
        assert!(
            meta["output_file_error"].is_string()
                && meta["output_file"].is_null()
                && p.contains("unavailable")
        );
        assert_eq!(meta["preview_bytes"], 4000);
    }
    #[test]
    fn only_expired_owned_logs_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let path = save(d.path(), "old").unwrap();
        let other = d.path().join("tool-notes.log");
        for p in [&path, &other] {
            fs::File::create(p)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - RETENTION - Duration::from_secs(10))
                .unwrap();
        }
        let fresh = save(d.path(), "new").unwrap();
        cleanup(d.path());
        assert!(!path.exists() && other.exists() && fresh.exists());
    }
}
