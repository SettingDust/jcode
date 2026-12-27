//! Plain running summary used by legacy and as the live path in shadow mode.
use super::*;
impl CompactionManager {
    pub(super) fn maybe_legacy(&mut self, all_messages: &[Message], provider: Arc<dyn Provider>) {
        if !self.should_compact_with(all_messages) {
            return;
        }

        let active = self.active_messages(all_messages);

        // Calculate cutoff within active messages.
        // Semantic mode uses relevance scoring; other modes use recency.
        let mut cutoff = match self.mode {
            crate::config::CompactionMode::Semantic => self.semantic_cutoff(active),
            _ => active.len().saturating_sub(RECENT_TURNS_TO_KEEP),
        };
        if cutoff == 0 {
            return;
        }

        // Adjust cutoff to not split tool call/result pairs
        cutoff = safe_compaction_cutoff(active, cutoff);
        if cutoff == 0 {
            return;
        }

        self.spawn_legacy(
            provider,
            active[..cutoff].to_vec(),
            self.mode_trigger_label(),
        );
    }
    pub(super) fn manual_legacy(
        &mut self,
        all_messages: &[Message],
        provider: Arc<dyn Provider>,
    ) -> Result<(), String> {
        let active = self.active_messages(all_messages);
        if active.len() <= RECENT_TURNS_TO_KEEP {
            return Err(format!(
                "Not enough messages to compact (need more than {}, have {})",
                RECENT_TURNS_TO_KEEP,
                active.len()
            ));
        }

        if self.context_usage_with(all_messages) < MANUAL_COMPACT_MIN_THRESHOLD {
            return Err(format!(
                "Context usage too low ({:.1}%) - nothing to compact",
                self.context_usage_with(all_messages) * 100.0
            ));
        }

        let mut cutoff = active.len().saturating_sub(RECENT_TURNS_TO_KEEP);
        if cutoff == 0 {
            return Err("No messages available to compact after keeping recent turns".to_string());
        }

        cutoff = safe_compaction_cutoff(active, cutoff);
        if cutoff == 0 {
            return Err("Cannot compact - would split tool call/result pairs".to_string());
        }

        self.spawn_legacy(provider, active[..cutoff].to_vec(), "manual");
        Ok(())
    }
    fn spawn_legacy(&mut self, provider: Arc<dyn Provider>, source: Vec<Message>, trigger: &str) {
        let count = source.len();
        let existing = self.active_summary.clone();
        self.pending_cutoff = count;
        self.pending_trigger = Some(trigger.into());
        let activity = self.schedule.scope.as_deref().map(activity::Running::start);
        self.pending_task = crate::runtime_activity::spawn(async move {
            let _activity = activity;
            let start = Instant::now();
            let result = generate_compaction_artifact(provider, source, existing).await;
            crate::bus::Bus::global().publish(crate::bus::BusEvent::CompactionFinished);
            result.map(|mut output| {
                output.duration_ms = start.elapsed().as_millis() as u64;
                output.summarized_messages = count;
                output
            })
        });
    }
}
