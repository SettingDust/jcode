//! One database per session. Rollback journaling keeps the main file's mtime
//! meaningful for discovery, prewarming and cross-process handoff checks.
use super::{Session, resume_cache::SessionFingerprint, session_journal_path_from_snapshot};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, mem, path::Path, time::Duration};

pub(super) fn is_database(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "sqlite3")
}

fn open(path: &Path, writable: bool) -> Result<Connection> {
    // Never create an empty session when a load races with deletion. Read-write
    // access lets SQLite recover a hot rollback journal after a crash.
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .or_else(|err| {
        if writable {
            Err(err)
        } else {
            Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
        }
    })?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

fn check_version(db: &Connection) -> Result<()> {
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(version == 1, "unsupported SQLite session version {version}");
    Ok(())
}

fn rows<T: DeserializeOwned>(db: &Connection, kind: &str) -> Result<Vec<T>> {
    let mut stmt = db.prepare_cached("SELECT pos, data FROM entries WHERE kind=? ORDER BY pos")?;
    let mut cursor = stmt.query([kind])?;
    let mut values = Vec::new();
    while let Some(row) = cursor.next()? {
        ensure!(
            row.get::<_, usize>(0)? == values.len(),
            "missing {kind} entry"
        );
        values.push(serde_json::from_slice(row.get_ref(1)?.as_blob()?)?);
    }
    Ok(values)
}

fn header(db: &Connection) -> Result<(Session, i64)> {
    let (data, revision): (Vec<u8>, i64) =
        db.query_row("SELECT data, revision FROM snapshot WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok((serde_json::from_slice(&data)?, revision))
}

pub(super) fn read(path: &Path, metadata_only: bool) -> Result<Session> {
    let mut db = open(path, false)?;
    let tx = db.transaction()?;
    check_version(&tx)?;
    let (mut session, revision) = header(&tx)?;
    if metadata_only {
        session.strip_transcript_for_remote_client();
    } else {
        session.messages = rows(&tx, "message")?;
        session.branches = rows(&tx, "branch")?;
        session.env_snapshots = rows(&tx, "env")?;
        session.memory_injections = rows(&tx, "memory")?;
        session.replay_events = rows(&tx, "replay")?;
    }
    tx.commit()?;
    session.persist_state.sqlite_revision = Some(revision);
    session.reset_persist_state(true);
    session.reset_provider_messages_cache();
    session.mark_memory_profile_dirty();
    Ok(session)
}

fn append<T: Serialize>(db: &Connection, kind: &str, items: &[T], start: usize) -> Result<()> {
    let mut stmt = db.prepare_cached("INSERT INTO entries(kind,pos,data) VALUES (?,?,?)")?;
    for (i, item) in items.iter().enumerate().skip(start) {
        stmt.execute(params![kind, i, serde_json::to_vec(item)?])?;
    }
    Ok(())
}

impl Session {
    // Retain all serializable session fields, including fields added later,
    // without copying the transcript on every append.
    fn sqlite_header(&mut self) -> Result<Vec<u8>> {
        let messages = mem::take(&mut self.messages);
        let branches = mem::take(&mut self.branches);
        let env = mem::take(&mut self.env_snapshots);
        let memory = mem::take(&mut self.memory_injections);
        let replay = mem::take(&mut self.replay_events);
        let result = serde_json::to_vec(self);
        self.messages = messages;
        self.branches = branches;
        self.env_snapshots = env;
        self.memory_injections = memory;
        self.replay_events = replay;
        Ok(result?)
    }

    fn write_database(
        &mut self,
        path: &Path,
        create: bool,
        full: bool,
        replace: bool,
    ) -> Result<i64> {
        let mut db = open(path, true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stub = self.persist_state.transcript_stripped;
        let (data, revision) = if create {
            ensure!(!stub, "cannot create a SQLite session from a startup stub");
            tx.execute_batch("CREATE TABLE snapshot(id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL, data BLOB NOT NULL);
                CREATE TABLE entries(kind TEXT NOT NULL, pos INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY(kind,pos)) WITHOUT ROWID;
                PRAGMA user_version=1;")?;
            (self.sqlite_header()?, 1)
        } else {
            check_version(&tx)?;
            let (mut prior, revision) = header(&tx)?;
            ensure!(prior.id == self.id, "SQLite session ID mismatch");
            if stub {
                let mut meta = self.journal_meta();
                meta.compaction_unchanged = true;
                prior.apply_journal_meta(meta);
                (prior.sqlite_header()?, revision)
            } else {
                ensure!(
                    replace || self.persist_state.sqlite_revision == Some(revision),
                    "SQLite session changed, reload before saving"
                );
                ensure!(
                    replace || !self.messages.is_empty() || self.persist_state.messages_len == 0,
                    "refusing an empty transcript checkpoint"
                );
                (self.sqlite_header()?, revision + 1)
            }
        };
        if !stub {
            let reset = create || full;
            if reset {
                tx.execute("DELETE FROM entries", [])?;
                append(&tx, "branch", &self.branches, 0)?;
            }
            let start = |n| if reset { 0 } else { n };
            let state = &self.persist_state;
            append(&tx, "message", &self.messages, start(state.messages_len))?;
            append(
                &tx,
                "env",
                &self.env_snapshots,
                start(state.env_snapshots_len),
            )?;
            append(
                &tx,
                "memory",
                &self.memory_injections,
                start(state.memory_injections_len),
            )?;
            append(
                &tx,
                "replay",
                &self.replay_events,
                start(state.replay_events_len),
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO snapshot(id,revision,data) VALUES(1,?,?)",
            params![revision, data],
        )?;
        tx.commit()?;
        Ok(revision)
    }

    pub(super) fn rewrite_existing_sqlite(&mut self, path: &Path) -> Result<()> {
        // Never recreate a session that disappeared after it was loaded.
        let revision = self.write_database(path, false, true, false)?;
        self.persist_state.sqlite_revision = Some(revision);
        self.reset_persist_state(true);
        Ok(())
    }

    fn staged_database(&mut self, target: &Path) -> Result<tempfile::TempPath> {
        let dir = target.parent().context("missing session directory")?;
        fs::create_dir_all(dir)?;
        let temp = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
        self.write_database(&temp, true, true, false)?;
        Ok(temp)
    }

    pub(super) fn save_sqlite(&mut self, path: &Path, full: bool) -> Result<()> {
        if full {
            self.trim_env_snapshots();
        }
        let revision = if path.try_exists()? {
            self.write_database(path, false, full, false)?
        } else {
            self.staged_database(path)?.persist_noclobber(path)?;
            1
        };
        self.persist_state.sqlite_revision = Some(revision);
        self.reset_persist_state(true);
        Ok(())
    }

    /// Install a complete transfer snapshot, bypassing normal append tracking.
    pub fn write_sqlite_snapshot(&self, path: &Path) -> Result<()> {
        let mut snapshot = self.clone();
        ensure!(
            !snapshot.persist_state.transcript_stripped,
            "missing transfer transcript"
        );
        if path.try_exists()? {
            snapshot.write_database(path, false, true, true)?;
        } else {
            snapshot.staged_database(path)?.persist_noclobber(path)?;
        }
        Ok(())
    }

    /// Offline migration. Verify a complete round trip before publishing, and
    /// never remove an unverified source or overwrite an existing database.
    pub fn migrate_to_sqlite(session_id: &str) -> Result<bool> {
        ensure!(
            !session_id.is_empty() && !session_id.contains(['/', '\\', ':']),
            "invalid session id"
        );
        let source = super::session_path(session_id)?.with_extension("json");
        if !source.try_exists()? {
            return Ok(false);
        }
        Self::migrate_snapshot(&source, session_id)
    }

    fn migrate_snapshot(source: &Path, session_id: &str) -> Result<bool> {
        let target = source.with_extension("sqlite3");
        let journal = session_journal_path_from_snapshot(source);
        ensure!(
            fs::symlink_metadata(source)?.is_file()
                && (!journal.try_exists()? || fs::symlink_metadata(&journal)?.is_file()),
            "invalid session source"
        );
        let before = SessionFingerprint::read(source).context("cannot fingerprint source")?;
        let mut session = Self::load_snapshot(source, true)?;
        ensure!(session.id == session_id, "session ID mismatch");
        let temp = session.staged_database(&target)?;
        let restored = read(&temp, false)?;
        ensure!(
            serde_json::to_vec(&session)? == serde_json::to_vec(&restored)?,
            "SQLite session verification failed"
        );
        ensure!(
            !super::session_presence()
                .iter()
                .any(|p| p.session_id == session_id)
                && !super::streaming_session_ids()
                    .iter()
                    .any(|id| id == session_id),
            "session is active"
        );
        ensure!(
            SessionFingerprint::read(source).as_ref() == Some(&before),
            "session changed during migration"
        );
        temp.persist_noclobber(&target)?;
        #[cfg(unix)]
        fs::File::open(target.parent().unwrap())?.sync_all()?;
        ensure!(
            SessionFingerprint::read(source).as_ref() == Some(&before),
            "source changed after SQLite publication, retained both files"
        );
        fs::remove_file(source)?;
        if journal.try_exists()? {
            fs::remove_file(journal)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::journal::SessionJournalEntry;
    use super::*;
    use crate::message::{ContentBlock, Role};

    fn message(s: &mut Session, text: &str) {
        s.add_message(
            Role::User,
            vec![ContentBlock::Text {
                text: text.into(),
                cache_control: None,
            }],
        );
    }

    #[test]
    fn sqlite_append_stub_rewrite_and_rollback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("session_sample.sqlite3");
        let mut s = Session::create_with_id("session_sample".into(), None, None);
        message(&mut s, "first");
        s.save_sqlite(&path, true)?;
        let mut stale = Session::load_from_path(&path)?;
        let mut stub = Session::load_metadata_from_path(&path)?;
        assert!(stub.messages.is_empty());
        message(&mut s, "second");
        s.save_sqlite(&path, false)?;
        stub.saved = true;
        stub.save_sqlite(&path, true)?;
        assert!(stale.save_sqlite(&path, true).is_err());
        let mut loaded = Session::load_from_path(&path)?;
        assert!(loaded.saved);
        assert_eq!(loaded.messages.len(), 2);
        loaded.messages.remove(0);
        loaded.save_sqlite(&path, true)?;
        let db = open(&path, true)?;
        db.execute_batch("CREATE TRIGGER reject BEFORE INSERT ON snapshot BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;")?;
        message(&mut loaded, "rolled back");
        assert!(loaded.save_sqlite(&path, false).is_err());
        let recovered = read(&path, false)?;
        assert_eq!(recovered.messages.len(), 1);
        assert_eq!(recovered.messages[0].id, s.messages[1].id);
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn sqlite_migration_checks_journal_before_removing_sources() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("session_sample.json");
        let journal = session_journal_path_from_snapshot(&path);
        let mut s = Session::create_with_id("session_sample".into(), None, None);
        message(&mut s, "first");
        fs::write(&path, serde_json::to_vec(&s)?)?;
        fs::write(&journal, "invalid\n")?;
        assert!(Session::migrate_snapshot(&path, &s.id).is_err());
        assert!(path.exists() && journal.exists() && !path.with_extension("sqlite3").exists());
        message(&mut s, "second");
        let entry = SessionJournalEntry {
            meta: s.journal_meta(),
            append_messages: s.messages[1..].to_vec(),
            append_env_snapshots: vec![],
            append_memory_injections: vec![],
            append_replay_events: vec![],
        };
        fs::write(&journal, serde_json::to_vec(&entry)?)?;
        assert!(Session::migrate_snapshot(&path, &s.id)?);
        assert!(!path.exists() && !journal.exists());
        let restored = Session::load_from_path(&path.with_extension("sqlite3"))?;
        assert_eq!(restored.messages.len(), 2);
        assert_eq!(restored.messages[1].id, s.messages[1].id);
        Ok(())
    }

    #[test]
    #[ignore = "local SQLite timing probe"]
    fn sqlite_timings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("session_sample.sqlite3");
        let mut s = Session::create_with_id("session_sample".into(), None, None);
        for _ in 0..1000 {
            message(&mut s, &"x".repeat(1024));
        }
        let start = std::time::Instant::now();
        s.save_sqlite(&path, true)?;
        let first = start.elapsed();
        let start = std::time::Instant::now();
        for _ in 0..20 {
            message(&mut s, "next");
            s.save_sqlite(&path, false)?;
        }
        let append = start.elapsed() / 20;
        let start = std::time::Instant::now();
        assert_eq!(read(&path, false)?.messages.len(), 1020);
        eprintln!(
            "SQLite 1000 x 1KiB initial={first:?} mean append={append:?} load={:?}",
            start.elapsed()
        );
        Ok(())
    }
}
