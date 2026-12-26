use crate::{session, storage};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::path::Path;

#[derive(Default, Serialize)]
struct MigrationReport {
    migrated: usize,
    skipped: usize,
    failed: usize,
    errors: Vec<(String, String)>,
}

pub fn run_session_migration(json: bool) -> Result<()> {
    ensure!(
        session::session_presence().is_empty() && session::streaming_session_ids().is_empty(),
        "Stop all running Jcode sessions before migrating transcripts to SQLite"
    );
    let directory = storage::jcode_dir()?.join("sessions");
    let report = migrate_directory(&directory, session::Session::migrate_to_sqlite)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for (id, error) in &report.errors {
            eprintln!("{id}: {error}");
        }
        println!(
            "SQLite migration: {} migrated, {} skipped, {} failed",
            report.migrated, report.skipped, report.failed
        );
    }
    ensure!(report.failed == 0, "Some session migrations failed");
    Ok(())
}

fn migrate_directory(
    directory: &Path,
    mut migrate: impl FnMut(&str) -> Result<bool>,
) -> Result<MigrationReport> {
    let mut report = MigrationReport::default();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(e) => return Err(e.into()),
    };
    // Finish enumeration before changing the directory. Each session may
    // publish a new database and remove both the snapshot and its journal.
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() || !session::is_session_snapshot(&path) {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("Invalid session filename")?;
        if path.extension().is_some_and(|ext| ext == "sqlite3") {
            if path.with_extension("json").try_exists()?
                || session::session_journal_path_from_snapshot(&path).try_exists()?
            {
                report.failed += 1;
                report.errors.push((
                    id.to_owned(),
                    "SQLite database and legacy files coexist. Review both before removing either."
                        .into(),
                ));
            } else {
                report.skipped += 1;
            }
            continue;
        }
        ids.push(id.to_owned());
    }
    ids.sort_unstable();
    for id in ids {
        match migrate(&id) {
            Ok(true) => report.migrated += 1,
            Ok(false) => report.skipped += 1,
            Err(error) => {
                report.failed += 1;
                report.errors.push((id, format!("{error:#}")));
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_skips_databases_and_journals_and_reports_partial_failure() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "session_a.json",
            "session_a.journal.jsonl",
            "session_b.sqlite3",
            "session_c.json",
            "session_d.json",
        ] {
            std::fs::write(temp.path().join(name), []).unwrap();
        }
        let report = migrate_directory(temp.path(), |id| match id {
            "session_a" => anyhow::bail!("broken snapshot"),
            "session_c" => Ok(true),
            "session_d" => Ok(false),
            _ => panic!("unexpected migration of {id}"),
        })
        .unwrap();
        assert_eq!((report.migrated, report.skipped, report.failed), (1, 2, 1));
        assert_eq!(report.errors[0].0, "session_a");
    }

    #[test]
    fn conflicting_files_are_reported_without_overwriting_either() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["session_a.json", "session_a.sqlite3"] {
            std::fs::write(temp.path().join(name), []).unwrap();
        }
        let report = migrate_directory(temp.path(), |_| panic!("conflicting transcripts")).unwrap();
        assert_eq!((report.migrated, report.skipped, report.failed), (0, 0, 1));
        assert_eq!(report.errors[0].0, "session_a");
    }
}
