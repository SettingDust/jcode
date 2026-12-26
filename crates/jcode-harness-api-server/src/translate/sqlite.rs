//! Read-only view of the local session database format in jcode-base/session/sqlite.rs.
use super::PersistedSessionMetadata;
use rusqlite::{Connection, OpenFlags};
use serde::de::DeserializeOwned;
use std::path::Path;

pub(super) fn is_database(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "sqlite3")
}

fn open(path: &Path) -> Option<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .ok()?;
    db.pragma_update(None, "trusted_schema", false).ok()?;
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .ok()?;
    (version == 1).then_some(db)
}

pub(super) fn metadata(path: &Path) -> Option<PersistedSessionMetadata> {
    let db = open(path)?;
    let data: Vec<u8> = db
        .query_row("SELECT data FROM snapshot WHERE id=1", [], |row| row.get(0))
        .ok()?;
    serde_json::from_slice(&data).ok()
}

pub(super) enum Order {
    Oldest,
    Newest,
}

/// Stop at the first usable prompt or at the requested number of visible
/// preview messages. Never materialize a long transcript to display a tail.
pub(super) fn scan_messages<T: DeserializeOwned>(
    path: &Path,
    order: Order,
    mut done: impl FnMut(T) -> bool,
) -> Option<()> {
    let db = open(path)?;
    let sql = match order {
        Order::Oldest => "SELECT data FROM entries WHERE kind='message' ORDER BY pos ASC",
        Order::Newest => "SELECT data FROM entries WHERE kind='message' ORDER BY pos DESC",
    };
    let mut stmt = db.prepare(sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    while let Some(row) = rows.next().ok()? {
        let bytes = row.get_ref(0).ok()?.as_blob().ok()?;
        if done(serde_json::from_slice(bytes).ok()?) {
            break;
        }
    }
    Some(())
}
