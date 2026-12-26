//! Session-local receipts for lines actually served by read/search/edit.
//! Cache fingerprints, never a second copy of the source file.
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Default)]
struct Index {
    snapshot: String,
    next: u64,
    rows: HashMap<String, Binding>,
}
#[derive(Serialize, Deserialize)]
struct Binding {
    line: usize,
    fingerprint: String,
    unique: bool,
    served: HashSet<String>,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn cache_path(path: &Path) -> Result<PathBuf> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let key = digest(path.as_os_str().as_encoded_bytes());
    Ok(crate::storage::jcode_dir()?
        .join("cache/hashline-v1")
        .join(key))
}

fn token(mut n: u64) -> String {
    const BASE: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut out = Vec::new();
    loop {
        out.push(BASE[(n % 62) as usize] as char);
        n /= 62;
        if n == 0 && out.len() >= 2 {
            break;
        }
    }
    out.into_iter().rev().collect()
}

fn parse_anchor(s: &str) -> Result<&str> {
    let s = s.trim();
    let (key, hint) = match s.split_once(':') {
        Some((a, b)) if a.parse::<usize>().is_ok() => (b, Some(a)),
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    ensure!(
        hint.is_none_or(|v| v.parse::<usize>().is_ok())
            && (2..=12).contains(&key.len())
            && key.bytes().all(|b| b.is_ascii_alphanumeric())
            && key.bytes().any(|b| b.is_ascii_alphabetic()),
        "[E_BAD_REF] expected an anchor from read or grep, got {s:?}"
    );
    Ok(key)
}

impl Index {
    fn lookup(
        &self,
        text: &str,
        start: &str,
        end: &str,
    ) -> Result<std::ops::RangeInclusive<usize>> {
        let start = parse_anchor(start)?;
        let end = parse_anchor(end)?;
        let get = |key: &str| {
            self.rows.get(key).ok_or_else(||anyhow!("[E_STALE_ANCHOR] {key} is stale or was not served for this file and session. Read the target again."))
        };
        let a = get(start)?.line;
        let b = get(end)?.line;
        ensure!(a <= b, "[E_BAD_RANGE] reversed anchor range");
        let mut rows: Vec<_> = self
            .rows
            .values()
            .filter(|v| (a..=b).contains(&v.line))
            .collect();
        ensure!(
            rows.len() == b - a + 1,
            "[E_UNSEEN] read every line in the range before editing"
        );
        if self.snapshot == digest(text.as_bytes()) {
            return Ok(a..=b);
        }
        rows.sort_unstable_by_key(|v| v.line);
        // Remap only uniquely identified rows. Identical lines cannot safely
        // be distinguished after a concurrent insertion/deletion.
        let mut positions = HashMap::new();
        for (i, line) in text.lines().enumerate() {
            positions
                .entry(digest(line.as_bytes()))
                .and_modify(|p| *p = None)
                .or_insert(Some(i));
        }
        let mut first = None;
        for (offset, row) in rows.iter().enumerate() {
            let pos=positions.get(&row.fingerprint).copied().flatten().filter(|_|row.unique)
                .ok_or_else(||anyhow!("[E_STALE_ANCHOR] old line {} changed or is ambiguous. Read the target again.",row.line+1))?;
            ensure!(
                pos == *first.get_or_insert(pos) + offset,
                "[E_STALE_ANCHOR] range changed. Read the target again."
            );
        }
        let pos = first.unwrap();
        Ok(pos..=pos + (b - a))
    }

    fn issue(&mut self, text: &str, indices: &[usize]) -> Vec<String> {
        let snapshot = digest(text.as_bytes());
        let lines: Vec<_> = text.lines().collect();
        let mut counts = HashMap::new();
        for line in &lines {
            *counts.entry(*line).or_insert(0usize) += 1;
        }
        if self.snapshot != snapshot {
            let mut positions = HashMap::new();
            if !self.rows.is_empty() {
                for (i, line) in lines.iter().enumerate() {
                    if counts[line] == 1 {
                        positions.insert(digest(line.as_bytes()), i);
                    }
                }
            }
            self.rows.retain(|_, row| {
                if row.unique
                    && let Some(&pos) = positions.get(&row.fingerprint)
                {
                    row.line = pos;
                    true
                } else {
                    false
                }
            });
            self.snapshot = snapshot;
        }
        let mut by_line: HashMap<_, _> = self
            .rows
            .iter()
            .map(|(key, row)| (row.line, key.clone()))
            .collect();
        indices
            .iter()
            .map(|&idx| {
                let Some(line) = lines.get(idx) else {
                    return String::new();
                };
                by_line
                    .entry(idx)
                    .or_insert_with(|| {
                        let key = loop {
                            let key = token(self.next);
                            self.next += 1;
                            if key.bytes().any(|b| b.is_ascii_alphabetic()) {
                                break key;
                            }
                        };
                        self.rows.insert(
                            key.clone(),
                            Binding {
                                line: idx,
                                fingerprint: digest(line.as_bytes()),
                                unique: counts[line] == 1,
                                served: HashSet::new(),
                            },
                        );
                        key
                    })
                    .clone()
            })
            .collect()
    }
}

fn load(path: &Path) -> Result<Index> {
    Ok(serde_json::from_reader(std::io::BufReader::new(
        File::open(path)?,
    ))?)
}
fn issue(session: &str, path: &Path, text: &str, indices: &[usize]) -> Result<Vec<String>> {
    let file = cache_path(path)?;
    let dir = file.parent().unwrap();
    fs::create_dir_all(dir)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(file.with_extension("lock"))?;
    lock.lock()?;
    let mut index = if file.exists() {
        load(&file)?
    } else {
        Index::default()
    };
    let keys = index.issue(text, indices);
    let owner = digest(session.as_bytes());
    for key in &keys {
        if let Some(binding) = index.rows.get_mut(key) {
            binding.served.insert(owner.clone());
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        use std::io::Write;
        let mut writer = std::io::BufWriter::new(&mut tmp);
        serde_json::to_writer(&mut writer, &index)?;
        writer.flush()?;
    }
    tmp.persist(&file)?;
    Ok(keys)
}

pub(crate) fn serve_many(session: &str, path: &Path, text: &str, indices: &[usize]) -> Vec<String> {
    if indices.is_empty() {
        return Vec::new();
    }
    issue(session, path, text, indices).unwrap_or_else(|err| {
        crate::logging::warn(&format!("hashline cache unavailable: {err}"));
        vec![String::new(); indices.len()]
    })
}
pub(crate) fn serve(session: &str, path: &Path, text: &str, idx: usize) -> String {
    serve_many(session, path, text, &[idx])
        .pop()
        .unwrap_or_default()
}
pub(crate) fn resolve_range(
    session: &str,
    path: &Path,
    text: &str,
    start: &str,
    end: &str,
) -> Result<std::ops::RangeInclusive<usize>> {
    let mut index = load(&cache_path(path)?).map_err(|_| {
        anyhow!("[E_UNSEEN] read this file in the current session before editing by anchor")
    })?;
    let owner = digest(session.as_bytes());
    index.rows.retain(|_, row| row.served.contains(&owner));
    index.lookup(text, start, end)
}
pub(crate) fn resolve(session: &str, path: &Path, text: &str, anchor: &str) -> Result<usize> {
    Ok(*resolve_range(session, path, text, anchor, anchor)?.start())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hashline_rejects_unseen_changed_and_ambiguous_rows() {
        let mut db = Index::default();
        let text = "first\nrepeat\nrepeat\nend\n";
        let ids = db.issue(text, &[0, 2, 3]);
        assert!(db.lookup(text, &ids[0], &ids[2]).is_err());
        assert_eq!(db.lookup(text, &ids[1], &ids[1]).unwrap(), 2..=2);
        let moved = format!("extra\n{text}");
        assert!(db.lookup(&moved, &ids[1], &ids[1]).is_err());
        assert_eq!(
            db.lookup(&moved, &format!("{}:4", ids[2]), &ids[2])
                .unwrap(),
            4..=4
        );
        assert!(db.lookup("first\nchanged", &ids[2], &ids[2]).is_err());
        let fresh = db.issue(&moved, &[1, 2, 3, 4]);
        assert_eq!(fresh[0], ids[0]);
        assert_ne!(fresh[1], fresh[2]);
        assert!(db.lookup(&moved, &ids[1], &ids[1]).is_err());
        assert_eq!(db.lookup(&moved, &fresh[0], &fresh[3]).unwrap(), 1..=4);
    }
    #[test]
    fn hashline_shared_identity_only_authorizes_seen_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unique.txt");
        let text = "one\ntwo\nthree\n";
        fs::write(&path, text).unwrap();
        let ids = serve_many("first", &path, text, &[0, 1, 2]);
        assert!(resolve("second", &path, text, &ids[1]).is_err());
        assert_eq!(
            serve_many("second", &path, text, &[2, 0]),
            [ids[2].clone(), ids[0].clone()]
        );
        assert!(resolve_range("second", &path, text, &ids[0], &ids[2]).is_err());
        assert_eq!(
            resolve_range("first", &path, text, &ids[0], &ids[2]).unwrap(),
            0..=2
        );
        let changed = "one\nreplacement\nthree\n";
        assert_ne!(serve("second", &path, changed, 1), ids[1]);
        assert!(resolve("first", &path, changed, &ids[1]).is_err());
        let file = cache_path(&path).unwrap();
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(file.with_extension("lock"));
    }
    #[test]
    fn hashline_tokens_are_unique_and_never_line_numbers() {
        let text = "a\n".repeat(4100);
        let keys = Index::default().issue(&text, &(0..4100).collect::<Vec<_>>());
        assert_eq!(
            keys.iter().collect::<std::collections::HashSet<_>>().len(),
            4100
        );
        assert!(keys.iter().all(|s| parse_anchor(s).is_ok()));
        assert_eq!(keys[0].len(), 2);
        assert_eq!(keys.last().unwrap().len(), 3);
    }
}
