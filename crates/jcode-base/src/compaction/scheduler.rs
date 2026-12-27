//! Decisions are made once at a request boundary. Preparation alone cannot publish.
use super::*;
use std::time::Duration;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pass {
    #[default]
    Defer,
    Prepare,
    Ready,
    Tools,
    Execute,
    Force,
    Emergency,
}
#[derive(Default)]
pub(super) struct Schedule {
    pub(super) scope: Option<String>,
    last: Option<Instant>,
    previous_read: u64,
    lost: bool,
    pub(super) pass: Pass,
    pub(super) bookmark: Vec<String>,
    pub(super) eligible: Vec<String>,
}
/// Reserve room for completion and estimation drift. The emergency wall
/// always uses the model window, even when a lower operator cap is set.
pub(super) fn capacity(window: usize) -> usize {
    window.saturating_sub((window / 12).min(22_000)).max(1)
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
            // A provider can retain the static prompt while evicting most of the history.
            self.lost = read.saturating_mul(2) < self.previous_read;
            self.previous_read = read;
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
        let tokens = self.effective_token_count_with(all);
        let limit = capacity(self.token_budget);
        let usage = tokens as f32 / limit as f32;
        let cold = !cfg.cache_aware || opportunity;
        let hard = self.model_token_budget.max(self.token_budget).max(1);
        let growth = self
            .token_history
            .iter()
            .rev()
            .zip(self.token_history.iter().rev().skip(1))
            .take(3)
            .map(|(now, prev)| now.saturating_sub(*prev))
            .max()
            .unwrap_or(0);
        let running_out =
            usage >= cfg.execute_threshold && growth >= limit.saturating_sub(tokens) as u64;
        let absolute = self.effective_reactive_threshold_tokens();
        self.schedule.pass = if tokens as f32 / hard as f32 >= CRITICAL_THRESHOLD {
            Pass::Emergency
        } else if self.suppress_compaction_until_new_message {
            Pass::Defer
        } else if usage >= cfg.force_threshold || running_out {
            Pass::Force
        } else if cold && usage >= cfg.execute_threshold {
            Pass::Execute
        } else if cold && !self.receipts.queue.is_empty() {
            Pass::Tools
        } else if usage >= self.effective_reactive_threshold()
            || (absolute > 0 && tokens >= absolute)
        {
            Pass::Ready
        } else if usage >= cfg.prepare_threshold
            || (!matches!(self.mode, crate::config::CompactionMode::Reactive)
                && self.should_compact_with(all))
        {
            Pass::Prepare
        } else {
            Pass::Defer
        };
        if matches!(
            self.schedule.pass,
            Pass::Force | Pass::Execute | Pass::Emergency
        ) {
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
        let ttl = crate::config::CompactionConfig::default()
            .adaptive
            .cache_ttl_secs;
        assert!(!s.opportunity(now, ttl));
        let next = now + Duration::from_secs(1499);
        assert!(!s.opportunity(next, ttl));
        let expired = next + Duration::from_secs(1500);
        assert!(s.opportunity(expired, ttl));
        assert!(!s.opportunity(expired, ttl));
        s.observe(Some(8000));
        s.observe(None);
        s.observe(Some(0));
        assert!(s.opportunity(Instant::now(), ttl));
        assert!(!s.opportunity(Instant::now(), ttl));
    }
    #[test]
    fn adaptive_pressure_and_opportunities() {
        let mut m = CompactionManager::with_config(Default::default()).with_budget(100000);
        let h = vec![Message::user("x"); 12];
        m.update_observed_input_tokens(70000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Prepare);
        m.observe_cache_read(Some(68_000));
        m.observe_cache_read(Some(8_000));
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Execute);
        m.update_observed_input_tokens(75000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Ready);
        m.update_observed_input_tokens(87000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Force);
        m.update_observed_input_tokens(96000);
        m.begin_cache_pass(&h);
        assert_eq!(m.schedule.pass, Pass::Emergency);
    }

    #[test]
    fn low_pressure_hint_never_schedules_historian() {
        let mut m = CompactionManager::with_config(Default::default()).with_budget(100000);
        m.queue_reduction(vec!["gone".to_string()]);
        m.observe_cache_read(Some(1234));
        m.observe_cache_read(Some(0));
        m.begin_cache_pass(&[]);
        assert_eq!(m.schedule.pass, Pass::Tools);
        m.reclaim_local(&[]);
        assert!(m.receipts.queue.is_empty());
        m.begin_cache_pass(&[]);
        assert_eq!(m.schedule.pass, Pass::Defer);
    }
}
