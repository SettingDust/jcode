mod compact;
pub(super) mod rtk;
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
pub(super) const MAX_FILE: usize = 100 * 1024 * 1024;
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
    render_counts(
        text,
        meta,
        saved,
        tail,
        mode,
        text.len(),
        text.lines().count(),
        None,
    )
}
fn render_counts(
    text: &str,
    meta: &mut Value,
    saved: anyhow::Result<PathBuf>,
    tail: Option<usize>,
    mode: Preview,
    total: usize,
    lines: usize,
    highlights: Option<&str>,
) -> String {
    let partial = text.starts_with(PARTIAL);
    let label = if partial {
        meta["capture_truncated"] = json!(true);
        "Partial capture"
    } else if mode == Preview::Running {
        "Running snapshot"
    } else {
        "Full output"
    };
    let available = saved.is_ok();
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
        .ceil_char_boundary(text.len().saturating_sub(budget - head.len()))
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
    // Never infer missing lines from a sampled head and tail.
    let mut digest = None;
    if !partial
        && mode != Preview::Running
        && tail.is_none()
        && available
        && meta["capture_truncated"] != true
        && oversized(text, mode)
    {
        if total == text.len() && highlights.is_none() {
            let mut scan = compact::Scan::for_size(total);
            scan.push(text.as_bytes());
            digest = scan.finish();
        }
        if let Some(summary) = highlights.or(digest.as_deref()) {
            let failed = meta["exit_code"].as_i64().is_some_and(|code| code != 0);
            let (front, back) = if failed {
                (1024, 4096)
            } else if summary.len() > 2048 {
                (1024, 2048)
            } else {
                (512, 1024)
            };
            let first = &text[..text.floor_char_boundary(front)];
            let last = &text[text
                .ceil_char_boundary(text.len().saturating_sub(back))
                .max(first.len())..];
            let message = format!(
                "{first}\n\n[Output truncated: {total} bytes, {lines} lines total. {location}]\n{summary}\n[End of output]\n{last}"
            );
            if message.len() <= mode.bytes()
                && message.len() <= shown * 4 / 5
                && message.lines().count() <= MAX_LINES
            {
                meta["truncated"] = json!(true);
                meta["compressed"] = json!(true);
                meta["total_bytes"] = json!(total);
                meta["total_lines"] = json!(lines);
                meta["preview_bytes"] = json!(first.len() + last.len() + summary.len());
                return message;
            }
        }
    }

    meta["truncated"] = json!(true);
    meta["total_bytes"] = json!(total);
    meta["total_lines"] = json!(lines);
    meta["preview_bytes"] = json!(shown);
    let mut message = notice(total.saturating_sub(shown));
    if message.len() > mode.bytes() {
        message = "[Output truncated. File information too long to display.]".into();
    }
    format!("{head}{message}{end}")
}

// Retain enough at each end for every preview mode. Count lines without
// allocating an entire log or a potentially unbounded individual line.
#[derive(Default)]
pub(super) struct LogSample {
    pub text: String,
    pub bytes: usize,
    pub lines: usize,
    pub highlights: Option<String>,
}

impl LogSample {
    pub(super) async fn read(path: PathBuf) -> std::io::Result<Self> {
        tokio::task::spawn_blocking(move || Self::from_file(&path)).await?
    }

    fn from_file(path: &Path) -> std::io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = fs::File::open(path)?;
        let len = file.metadata()?.len();
        if len <= (2 * LIMIT) as u64 {
            let mut data = Vec::new();
            file.take(len).read_to_end(&mut data)?;
            let text = String::from_utf8_lossy(&data).into_owned();
            return Ok(Self {
                highlights: None,
                bytes: data.len(),
                lines: text.lines().count(),
                text,
            });
        }
        let mut buf = vec![0u8; LIMIT];
        let mut lines = 0;
        let mut scan = compact::Scan::for_size(usize::try_from(len).unwrap_or(usize::MAX));
        let mut left = len;
        let mut head = String::new();
        while left > 0 {
            let n = left.min(LIMIT as u64) as usize;
            file.read_exact(&mut buf[..n])?;
            scan.push(&buf[..n]);
            if left == len {
                head = String::from_utf8_lossy(&buf).into_owned();
            }
            lines += buf[..n].iter().filter(|&&b| b == b'\n').count();
            left -= n as u64;
        }
        file.seek(SeekFrom::Start(len - LIMIT as u64))?;
        file.read_exact(&mut buf)?;
        lines += usize::from(buf.last() != Some(&b'\n'));
        head.push_str(&String::from_utf8_lossy(&buf));
        Ok(Self {
            highlights: scan.finish(),
            text: head,
            lines,
            bytes: len as usize,
        })
    }

    pub(super) fn preview(
        &self,
        path: PathBuf,
        meta: &mut Value,
        mode: Preview,
        tail: Option<usize>,
    ) -> String {
        if !oversized(&self.text, mode) && self.bytes == self.text.len() {
            return self.text.clone();
        }
        render_counts(
            &self.text,
            meta,
            std::path::absolute(path).map_err(Into::into),
            tail,
            mode,
            self.bytes,
            self.lines,
            self.highlights.as_deref(),
        )
    }
}

pub(super) fn create_log() -> anyhow::Result<(PathBuf, fs::File)> {
    let dir = crate::storage::jcode_dir()?.join("tool-output");
    let path = new_log_path(&dir)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path)?;
    Ok((path, file))
}

fn save(dir: &Path, text: &str) -> anyhow::Result<PathBuf> {
    let path = new_log_path(dir)?;
    crate::storage::write_text_secret(&path, text)?;
    Ok(path)
}
fn new_log_path(dir: &Path) -> anyhow::Result<PathBuf> {
    let dir = std::path::absolute(dir)?;
    fs::create_dir_all(&dir)?;
    anyhow::ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "invalid output directory"
    );
    let path = dir.join(format!("tool-{}.log", uuid::Uuid::new_v4().simple()));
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
    #[tokio::test]
    async fn big_file_keeps_real_counts_and_utf8_edges() {
        let d = tempfile::tempdir().unwrap();
        let text = format!("start\n{}end", "第九行\n".repeat(50000));
        let path = save(d.path(), &text).unwrap();
        let log = LogSample::read(path.clone()).await.unwrap();
        assert!(log.text.len() <= 2 * LIMIT + 6);
        let mut meta = json!({});
        let shown = log.preview(path, &mut meta, Preview::Direct, None);
        assert_eq!(meta["total_bytes"], text.len());
        assert_eq!(meta["total_lines"], 50002);
        assert!(shown.starts_with("start") && shown.ends_with("end") && !shown.contains('�'));
    }
    #[tokio::test]
    async fn highlights_use_the_original_middle_and_preserve_explicit_tail() {
        let dir = tempfile::tempdir().unwrap();
        let rows = (0..4000)
            .map(|i| format!("test module::case_{i} ... ok\n"))
            .collect::<String>();
        let data = format!("{rows}test 中文 ... FAILED\n{rows}test result: FAILED\n");
        let path = save(dir.path(), &data).unwrap();
        let log = LogSample::read(path.clone()).await.unwrap();
        assert!(!log.text.contains("中文"));
        let mut meta = json!({});
        let shown = log.preview(path.clone(), &mut meta, Preview::Direct, None);
        assert!(shown.contains("L4001 test 中文 ... FAILED") && shown.len() < 8192);
        assert_eq!(meta["compressed"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), data);
        for (mode, tail) in [(Preview::Running, None), (Preview::Finished, Some(3))] {
            let shown = log.preview(path.clone(), &mut json!({}), mode, tail);
            assert!(!shown.contains("highlights") && shown.ends_with("test result: FAILED\n"));
        }
        let shown = render(
            &data,
            &mut json!({}),
            Err(anyhow::anyhow!("no disk")),
            None,
            Preview::Direct,
        );
        assert!(shown.contains("no disk") && !shown.contains("highlights"));
    }

    #[test]
    fn adaptive_context_and_low_savings_fallback() {
        let data = "Checking sample\n".repeat(6000);
        let render_case = |data: &str, code: i32| {
            let mut meta = json!({"exit_code":code});
            let result = render(
                data,
                &mut meta,
                Ok("saved.log".into()),
                None,
                Preview::Direct,
            );
            (result.len(), meta["compressed"] == true)
        };
        let (short, a) = render_case(&data, 0);
        let (long, b) = render_case(&data, 1);
        assert!(a && b && long > short);
        assert!(!render_case(&"x\n".repeat(2001), 1).1);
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
