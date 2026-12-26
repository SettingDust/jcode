//! Local display cache. Preview text must never be appended to model history.
use anyhow::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf};

fn path(session: &str, call: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        !session.is_empty() && !call.is_empty(),
        "missing session or call id"
    );
    let key = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));
    Ok(crate::storage::jcode_dir()?
        .join("cache/codemode-previews")
        .join(key(session))
        .join(key(call)))
}

const LIMIT: u64 = 2 * 1024 * 1024;

pub(super) fn save(session: &str, call: &str, calls: &Value, previews: &Value) -> Result<()> {
    let dest = path(session, call)?;
    let dir = dest.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, &(calls, previews))?;
    temp.flush()?;
    anyhow::ensure!(
        temp.as_file().metadata()?.len() <= LIMIT,
        "preview too large"
    );
    temp.persist(&dest)?;
    // Keep a bounded tail per session. Cache eviction only affects expanded details.
    let mut entries = fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| {
            if e.file_name().len() != 64 {
                return None;
            }
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect::<Vec<_>>();
    entries.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut bytes = 0;
    for (i, (_, len, file)) in entries.into_iter().enumerate() {
        bytes += len;
        if (i >= 512 || bytes > 32 * 1024 * 1024) && file != dest {
            let _ = fs::remove_file(file);
        }
    }
    Ok(())
}

pub fn load(session: &str, call: &str, metadata: &str) -> Option<Value> {
    let file = fs::File::open(path(session, call).ok()?).ok()?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let (saved, previews): (Value, Value) =
        serde_json::from_reader(std::io::BufReader::new(file)).ok()?;
    let expected: Value = serde_json::from_str(metadata).ok()?;
    (saved == expected).then_some(previews)
}

#[test]
fn codemode_preview_requires_session_call_and_matching_receipt() {
    let id = format!("preview-test-{}", rand::random::<u64>());
    let receipt = serde_json::json!({"names":["read"],"total":1});
    let previews = serde_json::json!([{"input":{},"output":"preview", "truncated":false}]);
    save(&id, "call", &receipt, &previews).unwrap();
    assert_eq!(load(&id, "call", &receipt.to_string()), Some(previews));
    assert!(load("other", "call", &receipt.to_string()).is_none());
    assert!(load(&id, "call", "{}").is_none());
    assert!(load(&id, "other", &receipt.to_string()).is_none());
    let file = path(&id, "call").unwrap();
    fs::remove_file(&file).unwrap();
    let _ = fs::remove_dir(file.parent().unwrap());
}
