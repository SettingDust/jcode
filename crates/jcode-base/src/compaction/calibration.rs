use super::*;

impl CompactionManager {
    /// Bind measurements to the model even when two models share a window.
    pub fn set_calibration_model(&mut self, model: &str) {
        let model = model.trim();
        if self.calibration_model.as_deref() == Some(model) {
            return;
        }
        if self.calibration_model.is_some() {
            self.reset_token_measurements();
        }
        self.calibration_model = Some(model.to_owned());
    }

    pub(super) fn reset_token_measurements(&mut self) {
        self.cancel_preview();
        self.clear_observed_input_tokens();
        self.observed_payload.take();
        *self.estimate_calibration.get_mut() = 0;
        self.token_history.clear();
    }

    pub(super) fn scale_payload(&self, tokens: usize) -> usize {
        (tokens as f64 * self.estimate_calibration() as f64).ceil() as usize
    }

    /// Convert the remaining tokens after the caller reserves fixed overhead.
    pub(super) fn calibrated_char_budget(&self, tokens: usize) -> usize {
        (tokens as f64 * CHARS_PER_TOKEN as f64 / self.estimate_calibration() as f64) as usize
    }

    pub(super) fn adaptive_token_count(&self, raw: usize, observed: usize) -> usize {
        let overhead = estimate_compaction_tokens(None, 0, self.token_budget);
        let payload = raw.saturating_sub(overhead);
        // The stream already normalized split and inclusive cache accounting.
        // Pair that full prompt with one snapshot, even across concurrent reads.
        let baseline = self.observed_payload.get_or_init(|| {
            let measured = observed.saturating_sub(overhead);
            // Extreme discrepancies can reflect non-text inputs or bad usage.
            // Keep the full observation as a floor without training on it.
            if measured <= payload.saturating_mul(8) {
                self.learn_estimate_calibration(payload, measured);
            }
            payload
        });
        let growth = self.scale_payload(payload.saturating_sub(*baseline));
        raw.max(observed.saturating_add(growth))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> CompactionManager {
        let mut manager = CompactionManager::new();
        manager.compaction_config.strategy = "adaptive".into();
        manager.set_budget_for_provider(200_000, "openai");
        manager.set_calibration_model("a");
        manager
    }

    #[test]
    fn cache_hits_train_once_and_only_growth_is_added() {
        for report in [
            effective_context_tokens_from_usage("openai", 38_000, Some(30_000), None),
            effective_context_tokens_from_usage("anthropic", 8_000, Some(30_000), None),
        ] {
            let mut m = manager();
            assert_eq!(report, 38_000);
            m.token_budget = 200_000;
            m.update_observed_input_tokens(report);
            assert_eq!(m.adaptive_token_count(28_000, report as usize), 38_000);
            for _ in 0..2 {
                assert_eq!(m.adaptive_token_count(29_000, report as usize), 40_000);
                assert_eq!(m.calibrated_char_budget(1000), 2000);
            }
            m.clear_observed_input_tokens();
            assert_eq!(m.token_estimate_with(&[]), SYSTEM_OVERHEAD_TOKENS);
            assert_eq!(m.calibrated_char_budget(1000), 2000);
            m.update_observed_input_tokens(29_000);
            assert_eq!(m.adaptive_token_count(29_000, 29_000), 29_000);
        }
    }

    #[test]
    fn route_changes_discard_samples_but_refreshes_keep_them() {
        for change in 0..3 {
            let mut m = manager();
            m.learn_estimate_calibration(5000, 10_000);
            m.update_observed_input_tokens(10_000);
            m.push_token_snapshot(10_000);
            m.set_budget_for_provider(200_000, " openai ");
            m.set_calibration_model("a");
            assert_eq!(m.calibrated_char_budget(1000), 2000);
            match change {
                0 => m.set_calibration_model("b"),
                1 => m.set_provider("anthropic"),
                _ => m.set_budget(400_000),
            }
            assert!(m.token_history.is_empty());
            assert!(m.observed_input_tokens.is_none());
            assert_eq!(m.calibrated_char_budget(1000), 4000);
        }
    }

    #[test]
    fn outlier_remains_visible_without_poisoning_future_budgets() {
        let mut m = manager();
        m.token_budget = 200_000;
        m.update_observed_input_tokens(u64::MAX);
        assert_eq!(m.adaptive_token_count(28_000, usize::MAX), usize::MAX);
        assert_eq!(m.adaptive_token_count(30_000, usize::MAX), usize::MAX);
        assert!(m.hard_context_usage_with(&[]) > 1.0);
        assert_eq!(m.calibrated_char_budget(1000), 4000);
        m.update_observed_input_tokens(0);
        assert_eq!(m.effective_token_count_with(&[]), SYSTEM_OVERHEAD_TOKENS);
    }

    #[test]
    fn legacy_and_shadow_keep_whole_prompt_estimation() {
        for strategy in ["legacy", "shadow"] {
            let mut m = manager();
            m.token_budget = 200_000;
            m.compaction_config.strategy = strategy.into();
            m.update_observed_input_tokens(36_000);
            assert_eq!(m.effective_token_count_with(&[]), 36_000);
            m.clear_observed_input_tokens();
            assert_eq!(m.token_estimate_with(&[]), 36_000);
        }
    }

    #[test]
    fn usage_matches_request_before_next_message_growth() {
        let mut m = manager();
        m.token_budget = 200_000;
        let mut h = vec![Message::user(&"a".repeat(40000))];
        let _ = m.messages_for_api_with(&h);
        let raw = m.raw_token_estimate_with(&h);
        let observed = raw * 2 - SYSTEM_OVERHEAD_TOKENS;
        h.push(Message::user(&"b".repeat(4000)));
        m.update_observed_input_tokens(observed as u64);
        assert_eq!(
            m.effective_token_count_with(&h),
            observed + 2 * (m.raw_token_estimate_with(&h) - raw)
        );
    }
}
