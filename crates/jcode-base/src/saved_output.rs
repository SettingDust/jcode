//! Local, session-scoped rendered tool results. A reference is not a filesystem path.
use anyhow::{Context, Result, ensure};
use jcode_tool_types::ToolOutput;
use serde_json::json;
use std::{
    fs,
    future::Future,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const PREFIX: &str = "jcode-output://";
pub const MAX_FILE: usize = 100 * 1024 * 1024;
pub const RETENTION: Duration = Duration::from_secs(7 * 86400);
const QUOTA: u64 = 512 * 1024 * 1024;
const PAGE: usize = 32 * 1024;

tokio::task_local! { static SESSION: Option<Uuid>; }
fn owner(session: &str) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, session.as_bytes())
}
pub async fn scope<F: Future>(session: &str, enabled: bool, work: F) -> F::Output {
    let id = (enabled && !session.is_empty()).then(|| owner(session));
    let id = SESSION
        .try_with(|outer| if *outer == id { id } else { None })
        .unwrap_or(id);
    SESSION.scope(id, work).await
}
pub fn enabled() -> bool {
    SESSION.try_with(|s| s.is_some()).unwrap_or(false)
}
fn root() -> Result<PathBuf> {
    Ok(crate::storage::jcode_dir()?.join("saved-output"))
}
fn filename(session: Uuid, id: Uuid) -> String {
    format!("{}-{}.log", session.simple(), id.simple())
}
fn managed(name: &str) -> bool {
    name.strip_suffix(".log")
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(a, b)| {
            [a, b]
                .iter()
                .all(|part| part.len() == 32 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}
fn store(dir: &Path, session: Uuid, text: &str, quota: u64) -> Result<String> {
    ensure!(text.len() <= MAX_FILE, "output exceeds 100 MiB");
    fs::create_dir_all(dir)?;
    ensure!(
        fs::symlink_metadata(dir)?.is_dir(),
        "invalid output directory"
    );
    // Serialize quota checks across clients. Reject new files rather than evict live references.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".quota.lock"))?;
    lock.lock()?;
    let mut total = text.len() as u64;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !managed(&entry.file_name().to_string_lossy()) || !entry.file_type()?.is_file() {
            continue;
        }
        let m = entry.metadata()?;
        if m.modified()?.elapsed().is_ok_and(|age| age > RETENTION)
            && fs::remove_file(entry.path()).is_ok()
        {
            continue;
        }
        total = total.saturating_add(m.len());
    }
    ensure!(total <= quota, "saved output quota exhausted");
    let id = Uuid::new_v4();
    crate::storage::write_text_secret(&dir.join(filename(session, id)), text)?;
    Ok(format!("{PREFIX}{}", id.simple()))
}

pub async fn attach(output: &mut ToolOutput, original: String, partial: bool) {
    let Ok(Some(session)) = SESSION.try_with(|s| *s) else {
        return;
    };
    if original.is_empty()
        || output
            .metadata
            .as_ref()
            .is_some_and(|v| !v.is_object() || v.get("output_file").is_some())
    {
        return;
    }
    let bytes = original.len();
    let result = tokio::task::spawn_blocking(move || -> Result<_> {
        let reference = store(&root()?, session, &original, QUOTA)?;
        Ok((reference, original.lines().count()))
    })
    .await;
    let meta = output.metadata.get_or_insert_with(|| json!({}));
    meta["truncated"] = json!(true);
    meta["preview_bytes"] = json!(output.output.len());
    meta["total_bytes"] = json!(bytes);
    if partial {
        meta["capture_truncated"] = json!(true);
    }
    match result {
        Ok(Ok((reference, lines))) => {
            meta["output_file"] = json!(reference);
            meta["total_lines"] = json!(lines);
            let label = if partial {
                "Partial capture"
            } else {
                "Saved tool output"
            };
            output.output.push_str(&format!("\n\n[{label}: {reference} ({bytes} bytes, {lines} lines). Use read(file_path, start_line, limit) or agentgrep(path, query) in this session. Expires in 7 days.]"));
        }
        _ => {
            meta["output_file_error"] =
                json!("Saved output unavailable (size, quota or storage error)");
            output
                .output
                .push_str("\n[Unable to save tool output. Narrow the request.]");
        }
    }
}

pub fn is_reference(path: &str) -> bool {
    path.starts_with(PREFIX)
}
fn resolve(dir: &Path, session: Uuid, reference: &str) -> Result<PathBuf> {
    let token = reference
        .strip_prefix(PREFIX)
        .context("invalid output reference")?;
    ensure!(
        token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid output reference"
    );
    let path = dir.join(filename(session, Uuid::parse_str(token)?));
    ensure!(
        fs::symlink_metadata(dir)?.is_dir(),
        "invalid output directory"
    );
    let m = fs::symlink_metadata(&path)?;
    ensure!(
        m.is_file()
            && m.len() <= MAX_FILE as u64
            && !m.modified()?.elapsed().is_ok_and(|age| age > RETENTION),
        "expired output"
    );
    Ok(path)
}
fn scoped_path(reference: &str) -> Result<PathBuf> {
    let session = SESSION
        .try_with(|s| *s)
        .ok()
        .flatten()
        .context("local session required")?;
    resolve(&root()?, session, reference)
        .map_err(|_| anyhow::anyhow!("Saved output unavailable in this session or expired"))
}

// Support single-line JSON without loading the entire result. Offsets are UTF-8 bytes.
fn page(path: &Path, skip: usize, limit: usize, offset: Option<u64>) -> Result<String> {
    let mut file = BufReader::new(fs::File::open(path)?);
    if let Some(pos) = offset {
        file.seek(SeekFrom::Start(pos))?;
    } else {
        for _ in 0..skip {
            if file.skip_until(b'\n')? == 0 {
                break;
            }
        }
    }
    let start = file.stream_position()?;
    let mut data = Vec::new();
    file.by_ref().take(PAGE as u64 + 1).read_to_end(&mut data)?;
    let mut more = data.len() > PAGE;
    data.truncate(PAGE);
    let n = match std::str::from_utf8(&data) {
        Ok(_) => data.len(),
        Err(e) if more && e.error_len().is_none() => e.valid_up_to(),
        Err(e) => return Err(e.into()),
    };
    let text = std::str::from_utf8(&data[..n])?;
    let mut result = String::new();
    let mut consumed = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i >= limit || result.len() >= PAGE {
            more = true;
            break;
        }
        if offset.is_none() {
            result.push_str(&format!("{}|", skip + i + 1));
        }
        result.push_str(line);
        consumed += line.len();
    }
    if more {
        result.push_str(&format!(
            "\n[More saved output: read with byte_offset={}]",
            start + consumed as u64
        ));
    }
    if result.is_empty() {
        result.push_str("(empty range)");
    }
    Ok(result)
}
pub async fn read(
    reference: &str,
    skip: usize,
    limit: usize,
    offset: Option<u64>,
) -> Result<ToolOutput> {
    ensure!(limit > 0, "limit must be positive");
    let path = scoped_path(reference)?;
    let text = tokio::task::spawn_blocking(move || page(&path, skip, limit, offset)).await??;
    Ok(ToolOutput::new(text))
}

pub async fn grep(reference: &str, query: &str, regex: bool, limit: usize) -> Result<ToolOutput> {
    ensure!(
        !query.is_empty() && limit > 0,
        "provide a query and positive max_regions"
    );
    let path = scoped_path(reference)?;
    let pattern = if regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    let text = tokio::task::spawn_blocking(move || -> Result<String> {
        let re = regex::Regex::new(&pattern)?;
        let mut file = BufReader::new(fs::File::open(path)?);
        let mut buf = Vec::new();
        let mut out = String::new();
        let mut hits = 0;
        let mut pos = 0u64;
        for n in 1.. {
            buf.clear();
            let len = file
                .by_ref()
                .take(1024 * 1024)
                .read_until(b'\n', &mut buf)?;
            if len == 0 {
                break;
            }
            if len == 1024 * 1024 && buf.last() != Some(&b'\n') {
                out.push_str(&format!(
                    "[Line {n} exceeds search limit; read with byte_offset={pos}]"
                ));
                break;
            }
            let line = std::str::from_utf8(&buf)?.trim_end_matches(['\r', '\n']);
            if let Some(m) = re.find(line) {
                if hits >= limit || out.len() >= PAGE {
                    out.push_str("[More matches omitted]");
                    break;
                }
                let start = line.ceil_char_boundary(m.start().saturating_sub(140));
                let end = line.floor_char_boundary((m.start() + 400).min(line.len()));
                out.push_str(&format!("{n}|{}", &line[start..end]));
                if start > 0 || end < line.len() {
                    out.push_str(&format!(" [byte_offset={}]", pos + start as u64));
                }
                out.push('\n');
                hits += 1;
            }
            pos += len as u64;
        }
        if out.is_empty() {
            out.push_str("No matches");
        }
        Ok(out)
    })
    .await??;
    Ok(ToolOutput::new(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_and_quota_are_checked_before_read_or_write() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let a = owner("a");
        let r = store(dir, a, "hello", 5).unwrap();
        assert!(resolve(dir, owner("b"), &r).is_err());
        assert!(resolve(dir, a, "jcode-output://../bad").is_err());
        assert!(store(dir, a, "!", 5).is_err());
        let p = resolve(dir, a, &r).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello");
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - RETENTION - Duration::from_secs(10))
            .unwrap();
        assert!(resolve(dir, a, &r).is_err());
        fs::write(dir.join("other.log"), "leave").unwrap();
        store(dir, a, "after", 5).unwrap();
        assert!(!p.exists() && dir.join("other.log").exists());
    }
    #[test]
    fn concurrent_saves_share_quota_without_dropping_results() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(move || {
                    store(dir, owner("same"), "test", 16).unwrap();
                });
            }
        });
        assert!(store(dir, owner("same"), "!", 16).is_err());
    }
    #[test]
    fn page_resumes_inside_unicode_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.log");
        let text = format!("abc\n{}end\nlast", "界".repeat(15000));
        fs::write(&path, &text).unwrap();
        let first = page(&path, 1, 1, None).unwrap();
        assert!(first.starts_with("2|界"));
        let offset = first
            .split_once("byte_offset=")
            .unwrap()
            .1
            .trim_end_matches(']')
            .parse()
            .unwrap();
        let end = page(&path, 0, 100, Some(offset)).unwrap();
        assert_eq!(
            format!("{}{}", first[2..].split_once("\n[").unwrap().0, end),
            &text[4..]
        );
    }
    #[tokio::test]
    async fn disabled_scope_cannot_be_reenabled_by_subcalls() {
        scope(
            "a",
            false,
            scope("a", true, async {
                let mut result = ToolOutput::new("preview");
                attach(&mut result, "hidden".into(), false).await;
                assert!(result.metadata.is_none());
                assert_eq!(result.output, "preview");
            }),
        )
        .await;
    }
}
