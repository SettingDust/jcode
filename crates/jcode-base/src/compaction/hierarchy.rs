use super::*;
use jcode_compaction_core::{hierarchical_ranges, message_char_count};
use sha2::{Digest, Sha256};
use std::time::Duration;

type Layers = [String; 4];
type Key = [u8; 32];
#[derive(Default)]
pub(super) struct Stage {
    cache: Arc<std::sync::Mutex<HashMap<Key, Layers>>>,
    pending: Option<(usize, Key, bool)>,
    warmed: usize,
    retry: Option<Instant>,
}
impl Stage {
    pub(super) fn failed(&mut self) {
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
fn project(rows: &[(String, Layers)], budget: usize) -> String {
    let mut left = budget.saturating_sub(
        rows.iter()
            .map(|(id, t)| id.chars().count() + t[3].chars().count() + 2)
            .sum(),
    );
    let mut out = Vec::new();
    for (id, t) in rows.iter().rev() {
        let extra = |text: &String| text.chars().count().saturating_sub(t[3].chars().count());
        let selected = t.iter().find(|v| extra(v) <= left).unwrap_or(&t[3]);
        left -= extra(selected);
        out.push(format!("{id}\n{selected}"));
    }
    out.reverse();
    out.join("\n")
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
                let mut rows = Vec::new();
                for range in ranges {
                    let block = &source[range.clone()];
                    let mut hash = Sha256::new();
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
                            let t = tiers::summarize(model.clone(), block).await?;
                            let mut map = cache.lock().unwrap();
                            if map.len() >= 256 {
                                map.clear();
                            }
                            map.insert(id, t.clone());
                            t
                        }
                    };
                    rows.push((
                        format!(
                            "[L1 messages {}..{}; local records from 1]",
                            offset + range.start + 1,
                            offset + range.end
                        ),
                        layers,
                    ));
                }
                let mut frozen = old;
                if !preview
                    && frozen.chars().count() > limit / 2
                    && frozen.chars().count() > cfg.chunk_tokens
                {
                    let merge = route::resolve(
                        provider,
                        cfg.merge_model.as_deref().or(cfg.model.as_deref()),
                        cfg.reasoning_effort.as_deref(),
                    )?;
                    let merged = tiers::summarize(merge, &[Message::user(&frozen)]).await?;
                    let next = format!("[L2 messages 1..{offset}]\n{}", merged[0]);
                    if next.chars().count() < frozen.chars().count() {
                        frozen = next;
                    }
                }
                let delta = project(&rows, limit.saturating_sub(frozen.chars().count()));
                let text = if frozen.is_empty() {
                    delta
                } else {
                    format!("{frozen}\n{delta}")
                };
                crate::logging::info(&format!(
                    "[compaction] {label} model={} blocks={} source_chars={} projected_summary_chars={} target_chars={limit}",
                    model.model(),
                    rows.len(),
                    chars(&source),
                    text.chars().count()
                ));
                Ok(CompactionResult {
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
        let layers = ["full", "med", "lo", "x"].map(String::from);
        let rows = [("a".into(), layers.clone()), ("b".into(), layers)];
        assert_eq!(project(&rows, 0), "a\nx\nb\nx");
        assert_eq!(project(&rows, 11), "a\nx\nb\nfull");
        assert_ne!(
            fingerprint(&[Message::user("a")]).unwrap(),
            fingerprint(&[Message::user("b")]).unwrap()
        );
    }
}
