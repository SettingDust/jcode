//! Decisions are made once at a request boundary. Preparation alone cannot publish.
use super::*;
use std::time::Duration;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pass {
    #[default]
    Defer,
    Tools,
    Execute,
    Force,
    Emergency,
}
#[derive(Default)]
pub(super) struct Schedule {
    pub(super) scope: Option<String>,
    last: Option<Instant>,
    warm: bool,
    lost: bool,
    pub(super) pass: Pass,
    pub(super) bookmark: Vec<String>,
}
impl Schedule {
    fn opportunity(&mut self, now: Instant, ttl: u64) -> bool {
        let idle = self
            .last
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) >= Duration::from_secs(ttl));
        std::mem::take(&mut self.lost) || idle
    }
    fn observe(&mut self, read: Option<u64>) {
        if let Some(read) = read {
            self.lost = self.warm && read == 0;
            self.warm = read > 0;
        }
        self.last = Some(Instant::now());
    }
}
impl CompactionManager {
    pub fn set_preview_session(&mut self, id: &str) {
        if self.schedule.scope.as_deref() == Some(id) {
            return;
        }
        if self.schedule.scope.is_some() {
            if let Some(task) = self.pending_task.take() {
                task.abort();
            }
            self.pending_cutoff = 0;
            self.pending_trigger = None;
            self.schedule = Schedule::default();
            self.stage = Default::default();
        }
        self.schedule.scope = (!id.is_empty()).then(|| id.to_owned());
    }
    pub fn observe_cache_read(&mut self, read: Option<u64>) {
        self.schedule.observe(read);
    }
    pub(super) fn adaptive_enabled(&self) -> bool {
        self.compaction_config.strategy == "adaptive" && self.has_readable_history()
    }
    pub(super) fn begin_cache_pass(&mut self, all: &[Message]) {
        let cfg = &self.compaction_config.adaptive;
        let opportunity = self
            .schedule
            .opportunity(Instant::now(), cfg.cache_ttl_secs);
        let usage = self.context_usage_with(all);
        self.schedule.pass = if self.hard_context_usage_with(all) >= CRITICAL_THRESHOLD {
            Pass::Emergency
        } else if self.suppress_compaction_until_new_message {
            Pass::Defer
        } else if usage >= cfg.force_threshold {
            Pass::Force
        } else if self.should_compact_with(all)
            || ((!cfg.cache_aware || opportunity) && usage >= cfg.execute_threshold)
        {
            Pass::Execute
        } else if (!cfg.cache_aware || opportunity) && !self.receipts.queue.is_empty() {
            Pass::Tools
        } else {
            Pass::Defer
        };
        if self.schedule.pass != Pass::Defer {
            self.cancel_preview();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_miss_and_ttl_are_one_shot() {
        let mut s = Schedule::default();
        let now = Instant::now();
        assert!(!s.opportunity(now, 300));
        assert!(s.opportunity(now + Duration::from_secs(301), 300));
        s.observe(Some(8000));
        s.observe(None);
        s.observe(Some(0));
        assert!(s.opportunity(Instant::now(), 300));
        assert!(!s.opportunity(Instant::now(), 300));
    }
    #[test]
    fn adaptive_pressure_and_opportunities() {
        let mut m = CompactionManager::new().with_budget(100000);
        let h = vec![Message::user("x"); 12];
        m.update_observed_input_tokens(70000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Defer);
        m.observe_cache_read(Some(12000));
        m.observe_cache_read(Some(0));
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Execute);
        m.update_observed_input_tokens(87000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Force);
        m.update_observed_input_tokens(96000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Emergency);
    }

    #[test]
    fn low_pressure_hint_never_schedules_historian() {
        let mut m = CompactionManager::new().with_budget(100000);
        m.queue_reduction(vec!["gone".to_string()]);
        m.observe_cache_read(Some(1234));
        m.observe_cache_read(Some(0));
        m.begin_cache_pass(&[]);
        assert_eq!(m.schedule.pass, Pass::Tools);
        m.begin_cache_pass(&[]);
        assert_eq!(m.schedule.pass, Pass::Defer);
    }
}
