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
    pending: Option<(usize, Key, bool)>,
    adaptive_cache: Arc<std::sync::Mutex<HashMap<Key, Vec<(usize, Layers)>>>>,
    rebuild: Option<(usize, Key)>,
    warmed: usize,
    retry: Option<Instant>,
}
impl Stage {
    pub(super) fn failed(&mut self) {
        self.rebuild = None;
        if self.pending.take().is_some() {
            self.retry = Some(Instant::now() + Duration::from_secs(60));
        }
    }
}
fn fingerprint(messages: &[Message]) -> Result<Key> {
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, messages)?;
    Ok(digest.finalize().into())
}
fn chars(messages: &[Message]) -> usize {
    messages.iter().map(message_char_count).sum()
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Index {
    version: u8,
    covered: usize,
    legacy: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reduced: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    distant: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    snapshot: String,
    tree: tree::Tree,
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
        self.stage.pending.is_some_and(|(_, _, preview)| preview)
    }
    pub(super) fn cancel_preview(&mut self) {
        if self.stage.pending.is_some_and(|(_, _, preview)| preview) {
            if let Some(handle) = self.pending_task.take() {
                handle.abort();
            }
            self.stage.pending = None;
            self.pending_cutoff = 0;
            self.pending_trigger = None;
        }
    }

    pub(super) fn discard_stage(&mut self, all: &[Message], result: &CompactionResult) -> bool {
        if let Some((end, key)) = self.stage.rebuild.take() {
            self.stage = Stage::default();
            return self.compacted_count != end
                || all.get(..end).and_then(|s| fingerprint(s).ok()) != Some(key);
        }
        let Some((offset, key, preview)) = self.stage.pending.take() else {
            return false;
        };
        let Some(slice) = self.active_messages(all).get(..self.pending_cutoff) else {
            return true;
        };
        if offset != self.compacted_count || fingerprint(slice).ok() != Some(key) {
            self.stage = Stage::default();
            return true;
        }
        if preview {
            return true;
        }
        if result.summary_text.chars().count() >= self.summary_chars() + chars(slice) {
            self.stage.retry = Some(Instant::now() + Duration::from_secs(60));
            return true;
        }
        self.stage = Stage::default();
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compaction_projection_preserves_order_and_minimum() {
        assert_eq!(sections("[M0]\na\n[M1]\nb\n[W0]\nc").len(), 3);
        assert_ne!(
            fingerprint(&[Message::user("a")]).unwrap(),
            fingerprint(&[Message::user("b")]).unwrap()
        );
    }
}
