use anyhow::Result;
use std::path::{Path, PathBuf};

use super::PersistVectorMode;
use crate::storage;

pub fn session_path_in_dir(base: &Path, session_id: &str) -> PathBuf {
    let json = base.join("sessions").join(format!("{session_id}.json"));
    let sqlite = json.with_extension("sqlite3");
    // Existing sessions keep their format until explicitly migrated. A config
    // reload must never start a second history under the same ID.
    if sqlite.exists()
        || (!json.exists()
            && crate::config::config().session.backend == crate::config::SessionBackend::Sqlite)
    {
        sqlite
    } else {
        json
    }
}

pub fn is_session_snapshot(path: &Path) -> bool {
    match path.extension().and_then(|s| s.to_str()) {
        Some("sqlite3") => true,
        Some("json") => !path.with_extension("sqlite3").exists(),
        _ => false,
    }
}

pub(super) use crate::process_memory::estimate_json_bytes;

pub(super) fn file_len_or_zero(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

pub(super) fn persist_vector_mode_label(mode: PersistVectorMode) -> &'static str {
    match mode {
        PersistVectorMode::Clean => "clean",
        PersistVectorMode::Append => "append",
        PersistVectorMode::Full => "full",
    }
}

pub fn session_path(session_id: &str) -> Result<PathBuf> {
    let base = storage::jcode_dir()?;
    Ok(session_path_in_dir(&base, session_id))
}

pub fn session_journal_path_from_snapshot(path: &Path) -> PathBuf {
    let mut name = path
        .file_stem()
        .map(|stem| stem.to_os_string())
        .unwrap_or_default();
    name.push(".journal.jsonl");
    path.with_file_name(name)
}

pub fn session_journal_path(session_id: &str) -> Result<PathBuf> {
    Ok(session_journal_path_from_snapshot(&session_path(
        session_id,
    )?))
}

pub fn session_exists(session_id: &str) -> bool {
    session_path(session_id)
        .map(|path| path.exists())
        .unwrap_or(false)
}
