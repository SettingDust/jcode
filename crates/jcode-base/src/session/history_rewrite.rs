use super::*;
use anyhow::{Result, ensure};
use std::collections::HashMap;

impl Session {
    /// Remove active-path messages and atomically replace the compaction index.
    /// The caller selects whole turns and protects task history.
    pub fn apply_history_prune(
        &mut self,
        remove: &HashSet<String>,
        rebuilt: Option<StoredCompactionState>,
    ) -> Result<usize> {
        self.apply_history_rewrite(remove, &HashMap::new(), rebuilt)
    }

    /// Replace retained plain messages in place. Returns only the removal count.
    /// An empty edit is a no-op. Otherwise `None` clears the old compaction.
    pub fn apply_history_rewrite(
        &mut self,
        remove: &HashSet<String>,
        replacements: &HashMap<String, String>,
        rebuilt: Option<StoredCompactionState>,
    ) -> Result<usize> {
        if remove.is_empty() && replacements.is_empty() {
            return Ok(0);
        }
        ensure!(
            !self.id.is_empty()
                && !self.id.contains(['/', '\\', ':', '\0'])
                && !self.id.contains(".."),
            "invalid session ID"
        );
        let _guard = persistence::SAVES_IN_FLIGHT
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let path = session_path(&self.id)?;
        let mut next = self.prepare_history_rewrite(remove, replacements, rebuilt)?;
        next.refresh_agent_model_overrides()?;
        ensure!(
            next.migration_lease_block().is_none(),
            "session migration lease prevents rewrite"
        );
        self.commit_history_rewrite(next, &path)?;
        prewarm::invalidate(&self.id);
        self.notify_persisted();
        Ok(remove.len())
    }

    fn commit_history_rewrite(&mut self, mut next: Self, path: &Path) -> Result<()> {
        ensure!(sqlite::is_database(path), "history rewrite requires SQLite");
        next.updated_at = Utc::now();
        next.rewrite_existing_sqlite(path)?;
        *self = next;
        Ok(())
    }

    fn prepare_history_rewrite(
        &self,
        remove: &HashSet<String>,
        replacements: &HashMap<String, String>,
        rebuilt: Option<StoredCompactionState>,
    ) -> Result<Self> {
        ensure!(
            !self.externally_stored
                && !self.persist_state.transcript_stripped
                && self.persist_state.snapshot_exists
                && self.persist_state.sqlite_revision.is_some(),
            "history rewrite requires a complete local SQLite session"
        );
        ensure!(
            remove.len() < self.messages.len(),
            "cannot erase the entire transcript"
        );
        ensure!(
            rebuilt
                .as_ref()
                .is_none_or(|c| c.compacted_count <= self.messages.len() - remove.len()),
            "invalid rebuilt compaction boundary"
        );
        let mut positions = HashMap::new();
        let mut tools = HashMap::new();
        for (i, m) in self.messages.iter().enumerate() {
            ensure!(
                !m.id.is_empty() && positions.insert(&m.id, i).is_none(),
                "ambiguous message ID"
            );
            let deleted = remove.contains(&m.id);
            if deleted || replacements.contains_key(&m.id) {
                ensure!(!m.content.iter().any(|block| matches!(block, ContentBlock::Text { text, .. } if text.starts_with(SESSION_CONTEXT_PREFIX))), "cannot rewrite initial session context");
            }
            for block in m.content.iter() {
                let id = match block {
                    ContentBlock::ToolUse { id, .. } => id,
                    ContentBlock::ToolResult { tool_use_id, .. } => tool_use_id,
                    _ => continue,
                };
                ensure!(
                    *tools.entry(id).or_insert(deleted) == deleted,
                    "cannot split a tool exchange"
                );
            }
        }
        // Each nested branch ultimately shares the prefix of its outermost ancestor.
        let root_prefix = self
            .messages
            .iter()
            .take_while(|m| !is_visible_conversation_message(m))
            .count();
        let mut shared = 0;
        let mut archived = HashSet::new();
        for branch in &self.branches {
            for m in &branch.messages {
                ensure!(
                    !positions.contains_key(&m.id) && archived.insert(&m.id),
                    "ambiguous branch message ID"
                );
            }
        }
        for branch in &self.branches {
            match &branch.parent {
                Some(parent) if archived.contains(parent) => continue,
                Some(parent) => {
                    let Some(i) = positions.get(parent) else {
                        anyhow::bail!("missing branch parent")
                    };
                    shared = shared.max(*i + 1);
                }
                None => shared = shared.max(root_prefix),
            }
        }
        for id in remove.iter().chain(replacements.keys()) {
            ensure!(
                !(remove.contains(id) && replacements.contains_key(id)),
                "conflicting history edits"
            );
            let Some(i) = positions.get(id) else {
                anyhow::bail!("unknown active message ID")
            };
            ensure!(
                *i >= shared,
                "cannot rewrite history shared by another branch"
            );
        }
        let mut next = self.clone();
        next.messages.retain(|m| !remove.contains(&m.id));
        if self.branches.iter().any(|branch| branch.parent.is_none()) {
            ensure!(
                next.messages
                    .get(root_prefix)
                    .is_none_or(is_visible_conversation_message),
                "rewrite would extend another branch's implicit context"
            );
        }
        for m in &mut next.messages {
            if let Some(text) = replacements.get(&m.id) {
                ensure!(
                    !text.trim().is_empty()
                        && matches!(m.role, Role::User | Role::Assistant)
                        && is_visible_conversation_message(m)
                        && !m.content.is_empty()
                        && m.content
                            .iter()
                            .all(|b| matches!(b, ContentBlock::Text { .. })),
                    "expected an ordinary text message and nonempty summary"
                );
                m.content = vec![ContentBlock::Text {
                    text: text.clone(),
                    cache_control: None,
                }]
                .into();
                redaction::redact_shared_content(&mut m.content);
                ensure!(
                    is_visible_conversation_message(m),
                    "summary changes message visibility"
                );
                m.token_usage = None;
                m.tool_duration_ms = None;
            }
        }
        next.omitted_response_after
            .retain(|id| !remove.contains(id) && !replacements.contains_key(id));
        next.compaction = rebuilt.map(std::sync::Arc::new);
        next.provider_session_id = None;
        next.model_usage_turn_id = None;
        next.replay_events.clear();
        next.memory_injections.clear();
        next.title = None;
        next.backfill_prompt_title();
        next.release_provider_messages_cache();
        next.mark_memory_profile_dirty();
        Ok(next)
    }
}

#[cfg(test)]
#[path = "history_rewrite_tests.rs"]
mod tests;
