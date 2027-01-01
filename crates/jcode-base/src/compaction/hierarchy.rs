use super::*;
use jcode_compaction_core::{hierarchical_ranges, message_char_count};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[path = "adaptive.rs"]
mod adaptive;
#[path = "preview_store.rs"]
mod preview_store;
pub(super) use adaptive::Receipts;
type Layers = tiers::Digest;
type Key = [u8; 32];
#[derive(Default)]
pub(super) struct Stage {
    pending: Option<Pending>,
    adaptive_cache: Arc<std::sync::Mutex<HashMap<Key, Vec<(usize, Layers)>>>>,

    warmed: usize,
    retry: Option<Instant>,
}
enum Pending {
    Rebuild { end: usize, key: Key },
    History { offset: usize, key: Key, kind: Job },
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Preview,
    Publish,
    Manual,
}

impl Stage {
    pub(super) fn failed(&mut self) {
        if let Some(Pending::History { .. }) = self.pending.take() {
            self.retry = Some(Instant::now() + Duration::from_secs(60));
            self.warmed = 0;
        }
    }
}
pub(super) fn fingerprint(messages: &[Message]) -> Result<Key> {
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, messages)?;
    Ok(digest.finalize().into())
}
fn chars(messages: &[Message]) -> usize {
    messages.iter().map(message_char_count).sum()
}
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Index {
    pub(super) version: u8,
    pub(super) covered: usize,
    pub(super) legacy: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reduced: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    distant: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) snapshot: String,
    pub(super) tree: tree::Tree,
}

pub(super) fn sections(text: &str) -> Vec<ContentBlock> {
    let mut parts = Vec::new();
    for line in text.lines() {
        if matches!(line, "[M0]" | "[M1]" | "[W0]") || parts.is_empty() {
            parts.push(ContentBlock::Text {
                text: if parts.is_empty() {
                    "## Previous Conversation Summary\n\n".into()
                } else {
                    String::new()
                },
                cache_control: None,
            });
        }
        if let Some(ContentBlock::Text { text, .. }) = parts.last_mut() {
            text.push_str(line);
            text.push('\n');
        }
    }
    if let Some(ContentBlock::Text { text, .. }) = parts.last_mut() {
        text.push_str("\n---\n\n");
    }
    parts
}
impl CompactionManager {
    pub(super) fn preview_pending(&self) -> bool {
        matches!(
            self.stage.pending,
            Some(Pending::History {
                kind: Job::Preview,
                ..
            })
        )
    }
    pub(super) fn cancel_preview(&mut self) {
        if self.preview_pending() {
            if let Some(handle) = self.pending_task.take() {
                handle.abort();
            }
            self.stage.pending = None;
            self.pending_cutoff = 0;
            self.pending_trigger = None;
        }
    }

    pub(super) fn discard_stage(&mut self, all: &[Message], result: &mut CompactionResult) -> bool {
        let Some(job) = self.stage.pending.take() else {
            return false;
        };
        let manual = match job {
            Pending::Rebuild { end, key } => {
                if self.compacted_count != end
                    || all.get(..end).and_then(|s| fingerprint(s).ok()) != Some(key)
                {
                    return true;
                }
                true
            }
            Pending::History { offset, key, kind } => {
                let source = self.active_messages(all).get(..self.pending_cutoff);
                if offset != self.compacted_count
                    || source.and_then(|s| fingerprint(s).ok()) != Some(key)
                {
                    self.stage = Stage::default();
                    return true;
                }
                if kind == Job::Preview {
                    return true;
                }
                // Validate the original job before shrinking its commit boundary.
                // Only a complete leading sequence may replace the active prefix.
                let n = result.summarized_messages;
                let Some(index) = result.hierarchy.as_mut() else {
                    return true;
                };
                if n == 0
                    || n > self.pending_cutoff
                    || index.covered != offset + n
                    || result.covers_up_to_turn != index.covered
                    || !index.tree.valid(index.covered)
                {
                    return true;
                }
                self.pending_cutoff = n;
                index.snapshot = work::snapshot(&all[..index.covered]);
                kind == Job::Manual
            }
        };
        // Only the source prefix is fixed while the historian runs. Project
        // against the current tail, including suggestions queued in the interim.
        let Some(index) = result.hierarchy.as_mut() else {
            return true;
        };
        let Some(text) = self.project_history(all, index, manual) else {
            self.stage.retry = Some(Instant::now() + Duration::from_secs(60));
            return true;
        };
        result.summary_text = text;
        self.stage = Stage::default();
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projection_counts_section_bytes_and_keeps_frozen_prefix() {
        let mut cfg = crate::config::CompactionConfig::default();
        cfg.adaptive.cache_aware = true;
        cfg.adaptive.archive = true;
        let mut index: Index = serde_json::from_value(serde_json::json!({
            "version": 2, "covered": 1, "legacy": "旧摘要",
            "snapshot": "Task: 修复\nProgress: 已修改\nTools: edit: ok",
            "tree": {"nodes": {}, "roots": []}
        }))
        .unwrap();
        let mut meta = serde_json::to_value(tiers::Metadata::default()).unwrap();
        meta["constraints"] = serde_json::json!(["禁止提交"]);
        let digest = tiers::Digest {
            meta: serde_json::from_value(meta).unwrap(),
            layers: std::array::from_fn(|_| "历史证据".to_owned()),
        };
        index.tree.push(0, 1, digest.clone());
        let first = index.project(&cfg, 1024, false);
        let (prefix, _) = first.split_once("\n[W0]").unwrap();
        assert!(prefix.contains("历史证据"));
        assert_eq!(index.project(&cfg, first.len(), false), first);
        index.tree.push(1, 2, digest);
        index.covered = 2;
        let full = index.project(&cfg, 1024, false);
        assert!(full.starts_with(&format!("{prefix}\n[M1]\n")));
        assert_eq!(index.project(&cfg, full.len(), false), full);
        let smaller = index.project(&cfg, full.len() - 1, false);
        assert!(smaller.starts_with(prefix));
        assert!(!smaller.contains("[M1]"));
        let required = "[M0]\n旧摘要\n[W0]\nTask: 修复\nProgress: 已修改\n[n2] 禁止提交";
        for limit in required.len()..=full.len() {
            let text = index.project(&cfg, limit, true);
            assert!(text.len() <= limit, "{limit}: {text}");
            assert_eq!(index.project(&cfg, limit, false), text);
        }
        assert_eq!(index.project(&cfg, 0, true), required);
    }
}
