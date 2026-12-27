use super::*;
use jcode_compaction_core::{hierarchical_ranges, message_char_count};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[path = "adaptive.rs"]
mod adaptive;
pub(super) use adaptive::Receipts;
type Layers = tiers::Digest;
type Key = [u8; 32];
#[derive(Default)]
pub(super) struct Stage {
    cache: Arc<std::sync::Mutex<HashMap<Key, Layers>>>,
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
    pub(super) fn staged(&self) -> bool {
        matches!(
            self.compaction_config.strategy.as_str(),
            "hierarchical" | "shadow"
        ) && self
            .active_summary
            .as_ref()
            .is_none_or(|s| s.openai_encrypted_content.is_none())
    }
    pub(super) fn start_stage(
        &mut self,
        all: &[Message],
        provider: Arc<dyn Provider>,
        manual: bool,
    ) -> Result<(), String> {
        let cfg = self.compaction_config.clone();
        let active = self.active_messages(all);
        let preview = cfg.strategy == "shadow" || (!manual && !self.should_compact_with(all));
        if !manual
            && (self.stage.retry.is_some_and(|until| Instant::now() < until)
                || (preview
                    && (self.context_usage_with(all) < 0.50 || self.stage.warmed >= all.len())))
        {
            return Ok(());
        }
        let mut ranges =
            hierarchical_ranges(active, cfg.chunk_tokens, cfg.keep_recent_turns.max(1));
        ranges.retain(|r| r.end + MIN_TURNS_TO_KEEP <= active.len());
        if preview
            && !manual
            && ranges.last().is_some_and(|r| {
                chars(&active[r.clone()]) < cfg.chunk_tokens.saturating_mul(CHARS_PER_TOKEN)
            })
        {
            ranges.pop();
        }
        let Some(end) = ranges.last().map(|r| r.end) else {
            return Err("No complete unprotected turns to compact".into());
        };
        let offset = self.compacted_count;
        let source = active[..end].to_vec();
        let key = fingerprint(&source).map_err(|e| e.to_string())?;
        let old = self
            .active_summary
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default();
        let limit = ((self.token_budget as f32 * cfg.target_ratio) as usize)
            .saturating_mul(CHARS_PER_TOKEN)
            .saturating_sub(chars(&active[end..]) + SYSTEM_OVERHEAD_TOKENS * CHARS_PER_TOKEN);
        let mut index = self
            .index
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Index>(raw).ok())
            .filter(|i| i.version == 2 && i.covered == offset && i.tree.valid(offset))
            .unwrap_or_else(|| Index {
                version: 2,
                covered: offset,
                legacy: old,
                reduced: vec![],
                snapshot: String::new(),
                tree: Default::default(),
            });
        let cache = self.stage.cache.clone();
        let label = if preview {
            "hierarchical-preview"
        } else if manual {
            "hierarchical-manual"
        } else {
            "hierarchical"
        };
        let warmed = all.len();
        self.stage.pending = Some((offset, key, preview));
        self.stage.warmed = warmed;
        self.pending_cutoff = end;
        self.pending_trigger = Some(label.to_owned());
        self.pending_task = crate::runtime_activity::spawn(async move {
            let start = Instant::now();
            let work = async {
                let model = route::resolve(
                    provider.clone(),
                    cfg.model.as_deref(),
                    cfg.reasoning_effort.as_deref(),
                )?;
                let count = ranges.len();
                for range in ranges {
                    let block = &source[range.clone()];
                    let mut hash = Sha256::new();
                    let prior = index.tree.latest_gist();
                    hash.update(b"historian-v3");
                    hash.update(prior.unwrap_or_default().as_bytes());
                    hash.update(fingerprint(block)?);
                    hash.update(format!(
                        "{}:{}:{:?}",
                        model.name(),
                        model.model(),
                        model.reasoning_effort()
                    ));
                    let id: Key = hash.finalize().into();
                    let hit = cache.lock().unwrap().get(&id).cloned();
                    let layers = match hit {
                        Some(t) => t,
                        None => {
                            let t = tiers::summarize(model.clone(), block, prior).await?;
                            let mut map = cache.lock().unwrap();
                            if map.len() >= 256 {
                                map.clear();
                            }
                            map.insert(id, t.clone());
                            t
                        }
                    };
                    index
                        .tree
                        .push(offset + range.start, offset + range.end, layers);
                }
                if !preview && index.tree.needs_merge() {
                    let merge = route::resolve(
                        provider,
                        cfg.merge_model.as_deref().or(cfg.model.as_deref()),
                        cfg.reasoning_effort.as_deref(),
                    )?;
                    index
                        .tree
                        .fold(merge, cfg.chunk_tokens.saturating_mul(CHARS_PER_TOKEN))
                        .await?;
                }
                index.covered = offset + end;
                let work = work::snapshot(&source);
                let available =
                    limit.saturating_sub(work.chars().count() + index.legacy.chars().count() + 20);
                let (frozen, delta) = index.tree.render(available);
                let mut parts = Vec::new();
                if !index.legacy.is_empty() || !frozen.is_empty() {
                    parts.push(format!(
                        "[M0]\n{}{}{}",
                        index.legacy,
                        if !index.legacy.is_empty() && !frozen.is_empty() {
                            "\n"
                        } else {
                            ""
                        },
                        frozen
                    ));
                }
                if !delta.is_empty() {
                    parts.push(format!("[M1]\n{delta}"));
                }
                if !work.is_empty() {
                    parts.push(format!("[W0]\n{work}"));
                }
                let text = parts.join("\n");
                crate::logging::info(&format!(
                    "[compaction] {label} model={} blocks={} source_chars={} projected_summary_chars={} target_chars={limit}",
                    model.model(),
                    count,
                    chars(&source),
                    text.chars().count()
                ));
                Ok(CompactionResult {
                    hierarchy: Some(serde_json::to_string(&index)?),
                    summary_text: text,
                    openai_encrypted_content: None,
                    covers_up_to_turn: end,
                    duration_ms: start.elapsed().as_millis() as u64,
                    summarized_messages: end,
                })
            };
            let result = tokio::time::timeout(Duration::from_secs(cfg.summary_timeout_secs), work)
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("hierarchical compaction timeout")));
            crate::bus::Bus::global().publish(crate::bus::BusEvent::CompactionFinished);
            result
        });
        Ok(())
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
