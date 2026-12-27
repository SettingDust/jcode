//! Metadata only. The publisher and Herdr may run in different processes.
use super::{CompactionEvent, CompactionManager, LocalCompactionReason};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};

const LIMIT: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Trigger {
    Reactive,
    Proactive,
    Semantic,
    #[serde(rename = "adaptive-reclaim")]
    Reclaim,
    HardCompact,
    Threshold,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticCompaction {
    at: i64,
    trigger: Trigger,
    pre: Option<u64>,
    post: Option<u64>,
    saved: Option<u64>,
    duration_ms: Option<u64>,
    compacted: Option<usize>,
    active: Option<usize>,
    dropped: Option<usize>,
}

fn classify(label: &str, local: Option<LocalCompactionReason>) -> Option<Trigger> {
    use LocalCompactionReason::*;
    Some(match (label, local) {
        ("adaptive-reclaim", None) => Trigger::Reclaim,
        ("reactive", None) => Trigger::Reactive,
        ("proactive", None) => Trigger::Proactive,
        ("semantic", None) => Trigger::Semantic,
        ("hard_compact", Some(Critical | ContextOverflow)) => Trigger::HardCompact,
        ("hard_compact", Some(Threshold)) => Trigger::Threshold,
        _ => return None,
    })
}

fn path(session: &str) -> Option<PathBuf> {
    if session.is_empty()
        || !session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    Some(
        crate::storage::jcode_dir()
            .ok()?
            .join("compaction-history")
            .join(format!("session-{session}.json")),
    )
}

fn load(path: &Path) -> Vec<AutomaticCompaction> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut rows: Vec<AutomaticCompaction> =
        serde_json::from_reader(std::io::BufReader::new(std::io::Read::take(file, 32768)))
            .unwrap_or_default();
    rows.truncate(LIMIT);
    rows
}

/// Newest publication first. Call only from a storage worker.
pub fn recent_automatic_compactions(session: &str) -> Vec<AutomaticCompaction> {
    path(session).map(|p| load(&p)).unwrap_or_default()
}

fn append(path: &Path, row: AutomaticCompaction) -> anyhow::Result<()> {
    let mut rows = load(path);
    rows.insert(0, row);
    rows.truncate(LIMIT);
    crate::storage::write_json_fast(path, &rows)
}

fn writer() -> Option<mpsc::SyncSender<(String, AutomaticCompaction)>> {
    let (tx, rx) = mpsc::sync_channel::<(String, AutomaticCompaction)>(128);
    std::thread::Builder::new()
        .name("compaction-history".into())
        .spawn(move || {
            for (session, row) in rx {
                if let Some(path) = path(&session) {
                    let _ = append(&path, row);
                }
            }
        })
        .ok()?;
    Some(tx)
}

impl CompactionManager {
    pub(super) fn record_publication(&self, local: Option<LocalCompactionReason>) {
        static TX: OnceLock<Option<mpsc::SyncSender<(String, AutomaticCompaction)>>> =
            OnceLock::new();
        let (Some(session), Some(event)) = (&self.schedule.scope, &self.last_compaction) else {
            return;
        };
        let Some(trigger) = classify(&event.trigger, local) else {
            return;
        };
        let row = AutomaticCompaction::capture(trigger, event);
        if let Some(tx) = TX.get_or_init(writer) {
            let _ = tx.try_send((session.clone(), row));
        }
    }
}

impl AutomaticCompaction {
    fn capture(trigger: Trigger, event: &CompactionEvent) -> Self {
        Self {
            at: chrono::Utc::now().timestamp_millis(),
            trigger,
            pre: event.pre_tokens,
            post: event.post_tokens,
            saved: event.tokens_saved,
            duration_ms: event.duration_ms,
            compacted: event.messages_compacted,
            active: event.active_messages,
            dropped: event.messages_dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LocalCompactionReason::*;

    #[test]
    fn only_automatic_publications_are_eligible() {
        for label in [
            "manual",
            "adaptive-preview",
            "shadow-preview",
            "adaptive-rebuild",
            "unknown",
        ] {
            assert!(classify(label, None).is_none());
        }
        assert!(classify("hard_compact", Some(Manual)).is_none());
        for reason in [Critical, ContextOverflow, Threshold] {
            assert!(classify("hard_compact", Some(reason)).is_some());
        }
        for label in ["adaptive-reclaim", "reactive", "proactive", "semantic"] {
            assert_eq!(serde_json::to_value(classify(label, None)).unwrap(), label);
        }
        assert!(path("../session").is_none());
    }

    #[test]
    fn newest_32_publications_round_trip_as_metrics_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history/session-a.json");
        let event = CompactionEvent {
            trigger: "not copied".into(),
            pre_tokens: Some(100),
            post_tokens: Some(70),
            tokens_saved: Some(30),
            duration_ms: Some(42),
            messages_compacted: Some(5),
            active_messages: Some(3),
            messages_dropped: None,
            summary_chars: Some(500),
        };
        let start = chrono::Utc::now().timestamp_millis();
        for i in 0..=LIMIT {
            let mut row = AutomaticCompaction::capture(Trigger::Reactive, &event);
            assert!(row.at >= start);
            row.at = start + i as i64;
            append(&file, row).unwrap();
        }
        let rows = load(&file);
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows.last().unwrap().at, start + 1);
        assert_eq!(
            serde_json::to_value(&rows[0]).unwrap(),
            serde_json::json!({
                "at": start + LIMIT as i64, "trigger": "reactive", "pre": 100, "post": 70,
                "saved": 30, "durationMs": 42, "compacted": 5, "active": 3, "dropped": null
            })
        );
        std::fs::write(&file, b"invalid").unwrap();
        assert!(load(&file).is_empty());
    }
}
