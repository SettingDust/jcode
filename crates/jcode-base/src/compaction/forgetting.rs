//! Retention decisions belong to one publication, never to persisted summaries.
use super::*;
use crate::session::{Session, StoredCompactionState, StoredMessage};
use std::collections::HashSet;
use tiers::Retention;

#[cfg(test)]
#[path = "forgetting_tests.rs"]
mod tests;

fn plain(message: &StoredMessage, role: Role) -> Option<&str> {
    if message.role != role || message.display_role.is_some() {
        return None;
    }
    match &message.content[..] {
        [ContentBlock::Text { text, .. }]
            if !text.trim().is_empty() && !text.trim_start().starts_with('<') =>
        {
            Some(text)
        }
        _ => None,
    }
}

// Only completed read-only tools are disposable. Side effects and background
// handles cannot be proven settled by a semantic classification.
fn closed(span: &[StoredMessage]) -> bool {
    let Some((first, last)) = span.first().zip(span.last()) else {
        return false;
    };
    if plain(first, Role::User).is_none() || plain(last, Role::Assistant).is_none() {
        return false;
    }
    let mut calls = HashMap::new();
    let mut seen = HashSet::new();
    for m in span {
        if m.display_role.is_some() || m.content.is_empty() {
            return false;
        }
        for b in m.content.iter() {
            match b {
                ContentBlock::Text { text, .. }
                    if !text.trim_start().starts_with('<')
                        && !text.trim().is_empty()
                        && evidence::clean_text(text, 16384, 0) == *text =>
                {
                    ()
                }
                ContentBlock::ToolUse { id, name, .. }
                    if matches!(
                        name.as_str(),
                        "read" | "agentgrep" | "websearch" | "webfetch"
                    ) =>
                {
                    if id.is_empty() || !seen.insert(id) || calls.insert(id, name).is_some() {
                        return false;
                    }
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let Some(name) = calls.remove(tool_use_id) else {
                        return false;
                    };
                    // Ordinary read-only tools omit is_error on success. The
                    // call/result pairing above and outcome below are both required.
                    if content.trim().is_empty()
                        || content.contains(crate::message::TOOL_OUTPUT_MISSING_TEXT)
                        || content.contains("[truncated]")
                        || content.starts_with("[Tool result reduced")
                        || !matches!(
                            reduction::outcome(name, content, *is_error),
                            reduction::Outcome::Succeeded
                        )
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
    calls.is_empty()
}

impl CompactionManager {
    /// Consume the fresh plan once. A rejected save leaves the published
    /// non-destructive summary and the original transcript intact.
    pub fn apply_selective_forgetting(
        &mut self,
        session: &mut Session,
        covered: impl Fn(&Session, &str) -> bool,
    ) -> Result<Option<usize>> {
        let proposals = std::mem::take(&mut self.retention);
        let Some(key) = self.retention_key.take() else {
            return Ok(None);
        };
        let n = self.compacted_count;
        if proposals.is_empty()
            || !self.compaction_config.adaptive.selective_forgetting
            || !self.adaptive_enabled()
            || self.is_compacting()
            || n >= session.messages.len()
            || !self.persisted_state_matches(session.compaction.as_deref())
        {
            return Ok(None);
        }
        let Some(raw) = self.index.as_ref() else {
            return Ok(None);
        };
        let mut index: hierarchy::Index = serde_json::from_str(raw)?;
        if index.version != 2
            || !index.legacy.is_empty()
            || index.covered != n
            || !index.tree.valid(n)
        {
            return Ok(None);
        }
        let expected_len = session.messages.len();
        let all = session.provider_messages();
        if all.len() != expected_len || hierarchy::fingerprint(&all[..n])? != key {
            return Ok(None);
        }
        let mut cuts: HashSet<_> = jcode_compaction_core::hierarchical_ranges(
            all,
            0,
            self.compaction_config.keep_recent_turns.max(1),
        )
        .into_iter()
        .map(|r| r.end)
        .collect();
        cuts.insert(0);
        let mut changes = HashMap::new();
        let mut remove = HashSet::new();
        let mut replace = HashMap::new();
        for (start, end, action) in proposals {
            if start >= end || end > n || !cuts.contains(&start) || !cuts.contains(&end) {
                continue;
            }
            let span = &session.messages[start..end];
            if !closed(span) {
                continue;
            }
            let Some(p2) = index.tree.p2(start, end) else {
                continue;
            };
            let mut discard = span;
            let replacement = match action {
                Retention::Keep => continue,
                Retention::Memorized => {
                    if span.len() != 2
                        || !plain(&span[0], Role::User).is_some_and(|text| covered(session, text))
                    {
                        continue;
                    }
                    None
                }
                Retention::Obsolete => None,
                Retention::Summarize | Retention::Merge => {
                    // A generated digest is never promoted to a user instruction.
                    let label = "[Compacted historical exchange]";
                    let summary = format!("[Historical summary]\n{p2}");
                    let original = span
                        .iter()
                        .map(|m| message_char_count(&m.to_message()))
                        .sum::<usize>();
                    if original <= label.len() + summary.len()
                        || (action == Retention::Merge && span.len() < 4)
                    {
                        continue;
                    }
                    replace.insert(span[0].id.clone(), label.to_owned());
                    replace.insert(span[span.len() - 1].id.clone(), summary);
                    discard = &span[1..span.len() - 1];
                    Some(p2.to_owned())
                }
            };
            remove.extend(discard.iter().map(|m| m.id.clone()));
            changes.insert((start, end), replacement);
        }
        if changes.is_empty() {
            return Ok(None);
        }
        let Some(count) = index.tree.rewrite(&changes) else {
            return Ok(None);
        };
        anyhow::ensure!(count + remove.len() == n, "invalid history partition");
        let rebuilt = if count == 0 {
            None
        } else {
            let mut kept = Vec::with_capacity(session.messages.len() - remove.len());
            for m in &session.messages {
                if remove.contains(&m.id) {
                    continue;
                }
                let mut item = m.to_message();
                if let Some(text) = replace.get(&m.id) {
                    item.content = vec![ContentBlock::Text {
                        text: text.clone(),
                        cache_control: None,
                    }]
                    .into();
                }
                kept.push(item);
            }
            index.covered = count;
            index.snapshot = work::snapshot(&kept[..count]);
            let text = self
                .project_history(&kept, &mut index, true)
                .ok_or_else(|| anyhow::anyhow!("cannot reproject history"))?;
            Some(StoredCompactionState {
                hierarchy: Some(serde_json::to_string(&index)?),
                summary_text: text,
                openai_encrypted_content: None,
                covers_up_to_turn: count,
                original_turn_count: count,
                compacted_count: count,
            })
        };
        let removed = session.apply_history_rewrite(&remove, &replace, rebuilt)?;
        if let Some(state) = session.compaction.as_deref() {
            self.restore_persisted_stored_state_with(state, &session.messages);
        } else {
            let mut fresh = Self::with_config(self.compaction_config.clone());
            fresh.set_context_cap_override(self.context_cap_override);
            fresh.set_budget_for_provider(
                self.model_token_budget,
                self.active_provider.as_deref().unwrap_or_default(),
            );
            fresh.seed_restored_stored_messages_with(&session.messages);
            *self = fresh;
        }
        Ok(Some(removed))
    }
}
