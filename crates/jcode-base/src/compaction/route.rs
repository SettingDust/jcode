use super::*;

pub(super) fn resolve(
    provider: Arc<dyn Provider>,
    model: Option<&str>,
    effort: Option<&str>,
) -> anyhow::Result<Arc<dyn Provider>> {
    let current = provider.model();
    let target = model.map(str::trim).unwrap_or(&current);
    anyhow::ensure!(!target.is_empty(), "Compaction model cannot be empty");
    let isolated = provider.fork();
    anyhow::ensure!(
        !Arc::ptr_eq(&provider, &isolated),
        "Provider cannot isolate compaction requests"
    );
    let check_route = || -> Result<()> {
        anyhow::ensure!(
            isolated.name() == provider.name()
                && isolated.runtime_display_name() == provider.runtime_display_name()
                && isolated.serving_provider() == provider.serving_provider()
                && isolated.credential_mode() == provider.credential_mode(),
            "Compaction cannot switch provider or credential mode"
        );
        anyhow::ensure!(
            !isolated.owns_agent_loop() && !isolated.relays_remote_agent_activity(),
            "Compaction requires an inference-only provider"
        );
        Ok(())
    };
    check_route()?;
    isolated.set_session_id(&format!("compaction-{}", uuid::Uuid::new_v4()));
    if target != current {
        // Only the active provider's switching list, never the global catalog.
        anyhow::ensure!(
            !target.contains([':', '@'])
                && isolated
                    .available_models_for_switching()
                    .iter()
                    .any(|m| m == target),
            "Compaction model is not available on the current provider"
        );
        isolated.set_model(target)?;
    }
    check_route()?;
    anyhow::ensure!(
        isolated.model() == target,
        "Provider did not select the requested compaction model"
    );
    if let Some(value) = effort {
        isolated.set_reasoning_effort(value)?;
        anyhow::ensure!(
            isolated.reasoning_effort().as_deref() == Some(value),
            "Compaction reasoning effort not applied"
        );
    }
    isolated.ensure_inference_ready()?;
    Ok(isolated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Fake(Mutex<String>, Mutex<Option<String>>, Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl Provider for Fake {
        async fn complete(
            &self,
            _: &[Message],
            _: &[crate::message::ToolDefinition],
            _: &str,
            _: Option<&str>,
        ) -> Result<crate::provider::EventStream> {
            unreachable!()
        }
        async fn complete_simple_with_usage(
            &self,
            _prompt: &str,
            instruction: &str,
        ) -> Result<(String, jcode_provider_core::SimpleCompletionUsage)> {
            anyhow::ensure!(
                std::env::var("JCODE_TEST_PREVIEW_REPLAY").as_deref() != Ok("read"),
                "offline"
            );
            let call = self.2.fetch_add(1, Ordering::SeqCst);
            if self.model() == "slow_batch" {
                tokio::time::sleep(std::time::Duration::from_secs(40)).await;
            }
            if self.model() == "stall" && call == 1 {
                return std::future::pending().await;
            }
            if (self.model() == "retention" || self.model() == "stall" && call == 0)
                && instruction.contains("memorized")
            {
                return Ok((r#"{"units":[{"end":2,"retention":"obsolete","digest":{"summary":{"p1":"detail","p2":"verification","p3":"partial","p4":"gist"},"importance":20,"facts":[],"constraints":[],"decisions":[],"openTasks":[],"events":[],"userObservations":[]}}]}"#.into(), Default::default()));
            }
            if self.model() == "retry" && !instruction.contains("Previous output invalid") {
                return Ok(("{}".into(), Default::default()));
            }
            Ok((
                r#"{"summary":{"p1":"detail","p2":"verification","p3":"partial","p4":"gist"},"importance":92,"facts":[],"constraints":["no push"],"decisions":[],"openTasks":[],"events":[],"userObservations":[]}"#.into(),
                Default::default(),
            ))
        }
        fn name(&self) -> &str {
            if self.model() == "redirect" {
                "other"
            } else {
                "local"
            }
        }
        fn model(&self) -> String {
            self.0.lock().unwrap().clone()
        }
        fn reasoning_effort(&self) -> Option<String> {
            self.1.lock().unwrap().clone()
        }
        fn set_reasoning_effort(&self, value: &str) -> Result<()> {
            *self.1.lock().unwrap() = Some(value.into());
            Ok(())
        }
        fn fork(&self) -> Arc<dyn Provider> {
            Arc::new(Self(
                Mutex::new(self.model()),
                Default::default(),
                self.2.clone(),
            ))
        }
        fn available_models(&self) -> Vec<&'static str> {
            vec!["small", "redirect", "ignored"]
        }
        fn set_model(&self, model: &str) -> Result<()> {
            if model != "ignored" {
                *self.0.lock().unwrap() = model.into();
            }
            Ok(())
        }
    }

    fn chat() -> Arc<dyn Provider> {
        Arc::new(Fake(
            Mutex::new("chat".into()),
            Default::default(),
            Default::default(),
        ))
    }

    #[test]
    fn default_forks_chat() {
        let p = chat();
        let fork = resolve(p.clone(), None, None).unwrap();
        assert!(!Arc::ptr_eq(&p, &fork));
        assert_eq!(fork.model(), "chat");
    }

    #[test]
    fn switches_only_fork() {
        let p = chat();
        let fork = resolve(p.clone(), Some("small"), Some("low")).unwrap();
        assert_eq!(fork.model(), "small");
        assert_eq!(fork.reasoning_effort().as_deref(), Some("low"));
        assert_eq!(p.reasoning_effort(), None);
        assert_eq!(p.model(), "chat");
    }

    #[test]
    fn rejects_invalid_or_redirected_model() {
        let p = chat();
        for model in [" ", "unknown", "other:small", "redirect", "ignored"] {
            assert!(resolve(p.clone(), Some(model), None).is_err());
            assert_eq!(p.model(), "chat");
        }
    }

    #[tokio::test]
    async fn malformed_adaptive_response_retries_once() {
        let p = chat();
        p.set_model("retry").unwrap();
        let units = tiers::adaptive(p, &[Message::user("local only")], "", false)
            .await
            .unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].0, 1);
    }
    async fn settle(manager: &mut CompactionManager, history: &[Message]) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while manager.pending_task.is_some() {
                tokio::task::yield_now().await;
                manager.check_and_apply_compaction_with(history);
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn retention_defaults_on_and_only_runs_on_fresh_publication() {
        let history = vec![
            Message::user(&"x".repeat(4096)),
            Message::assistant_text("done"),
            Message::user("next"),
            Message::user("now"),
        ];
        for enabled in [false, true] {
            let mut manager = CompactionManager::with_config(Default::default());
            assert!(manager.compaction_config.adaptive.selective_forgetting);
            manager.compaction_config.adaptive.selective_forgetting = enabled;
            manager.compaction_config.keep_recent_turns = 2;
            let p = chat();
            p.set_model("retention").unwrap();
            manager.start_adaptive(&history, p, true, None).unwrap();
            settle(&mut manager, &history).await;
            let state = manager.persisted_state().unwrap();
            assert_eq!(manager.retention.len(), usize::from(enabled));
            assert_eq!(manager.retention_key.is_some(), enabled);
            assert!(!state.hierarchy.as_ref().unwrap().contains("obsolete"));
            manager.restore_persisted_state(&state, history.len());
            assert!(manager.retention.is_empty() && manager.retention_key.is_none());
        }
    }

    include!("long_checkpoint_tests.rs");

    fn checkpoint_fixture(count: usize) -> (CompactionManager, Vec<Message>, Arc<Fake>) {
        let mut manager = CompactionManager::with_config(Default::default()).with_budget(100_000);
        manager.compaction_config.keep_recent_turns = 2;
        manager.compaction_config.chunk_tokens = 512;
        manager.compaction_config.summary_timeout_secs = 1;
        manager.compaction_config.adaptive.persist_previews = false;
        let mut history = vec![];
        for i in 0..count {
            history.push(Message::user(&format!("block {i} {}", "x".repeat(4096))));
            history.push(Message::assistant_text("finished"));
        }
        history.extend([Message::user("next"), Message::user("now")]);
        let model = Arc::new(Fake(
            Mutex::new("stall".into()),
            Default::default(),
            Default::default(),
        ));
        (manager, history, model)
    }

    #[tokio::test]
    async fn timeout_resumes_at_failed_block_without_replaying_retention() {
        let (mut m, h, p) = checkpoint_fixture(3);
        m.start_adaptive(&h, p.clone(), true, None).unwrap();
        settle(&mut m, &h).await;
        assert!(m.persisted_state().is_none());
        assert_eq!(p.2.load(Ordering::SeqCst), 2);
        m.start_adaptive(&h, p.clone(), true, None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(m.compacted_count, 6);
        assert_eq!(p.2.load(Ordering::SeqCst), 4);
        assert!(m.retention.is_empty() && m.retention_key.is_none());
    }

    #[tokio::test]
    async fn automatic_timeout_commits_only_complete_prefix() {
        let (mut m, h, p) = checkpoint_fixture(3);
        m.compaction_config.adaptive.cache_aware = false;
        m.schedule.pass = scheduler::Pass::Force;
        m.start_adaptive(&h, p.clone(), false, None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(m.compacted_count, 2);
        assert_eq!(
            m.take_compaction_event().unwrap().messages_compacted,
            Some(2)
        );
        assert_eq!(m.active_messages(&h).len(), 6);
        assert!(
            !m.persisted_state()
                .unwrap()
                .summary_text
                .contains("block 1")
        );
        m.start_adaptive(&h, p.clone(), false, None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(p.2.load(Ordering::SeqCst), 4);
        assert_eq!(m.compacted_count, 6);
    }

    #[tokio::test]
    async fn bounded_publication_extends_cached_prefix_below_savings_floor() {
        let (mut m, h, p) = checkpoint_fixture(6);
        p.set_model("chat").unwrap();
        m.schedule.pass = scheduler::Pass::Force;
        m.start_adaptive(&h, p.clone(), false, None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(p.2.load(Ordering::SeqCst), 4);
        assert_eq!(m.compacted_count, 0);
        m.compaction_config.adaptive.cache_aware = false;
        m.start_adaptive(&h, p.clone(), true, None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(p.2.load(Ordering::SeqCst), 6);
        assert_eq!(m.compacted_count, 12);
    }

    #[tokio::test]
    async fn adaptive_publish_restore_and_rebuild() {
        let mut manager = CompactionManager::with_config(Default::default());
        manager.compaction_config.keep_recent_turns = 2;
        manager.compaction_config.chunk_tokens = 512;
        let mut history = vec![
            Message::user(&"x".repeat(4096)),
            Message::assistant_text("done"),
            Message::user(&"y".repeat(4096)),
            Message::assistant_text("done"),
            Message::user("next"),
            Message::user("now"),
        ];
        manager
            .start_adaptive(&history, chat(), true, None)
            .unwrap();
        settle(&mut manager, &history).await;
        let state = manager.persisted_state().unwrap();
        assert_eq!(state.compacted_count, 4);
        assert!(state.summary_text.contains("[M0]") && state.summary_text.contains("no push"));
        manager.restore_persisted_state(&state, history.len());
        assert!(
            manager
                .rebuild_with(&history, chat(), Some((2, 3)))
                .is_err()
        );
        for range in [Some((1, 2)), None] {
            manager.rebuild_with(&history, chat(), range).unwrap();
            settle(&mut manager, &history).await;
            assert_eq!(manager.active_messages(&history).len(), 2);
            assert_eq!(
                manager.last_compaction.take().unwrap().trigger,
                "adaptive-rebuild"
            );
        }
        manager.rebuild_with(&history, chat(), None).unwrap();
        history[0] = Message::user("new branch");
        settle(&mut manager, &history).await;
        assert!(manager.last_compaction.is_none());
    }
    #[tokio::test]
    async fn default_compaction_rejects_stale_source() {
        let mut manager = CompactionManager::with_config(Default::default());
        manager.compaction_config.keep_recent_turns = 2;
        let mut history = vec![
            Message::user(&"x".repeat(4096)),
            Message::assistant_text("done"),
            Message::user("next"),
            Message::user("now"),
        ];
        manager.force_compact_with(&history, chat()).unwrap();
        // Prove the provider returned a usable artifact before changing its source.
        let task = manager.pending_task.take().unwrap();
        let result = task.await.unwrap().unwrap();
        manager.pending_task = Some(tokio::spawn(async move { Ok(result) }));
        history[0] = Message::user("different");
        settle(&mut manager, &history).await;
        assert!(manager.persisted_state().is_none());
    }

    #[tokio::test]
    async fn hot_history_stays_frozen_until_one_combined_publication() {
        let mut m = CompactionManager::with_config(Default::default()).with_budget(272_000);
        let mut call = Message::assistant_text("");
        call.content = vec![ContentBlock::ToolUse {
            id: "tail".into(),
            name: "read".into(),
            input: serde_json::json!({}),
            thought_signature: None,
        }]
        .into();
        let mut history = vec![
            Message::user(&"x".repeat(120_000)),
            Message::assistant_text("done"),
            Message::user("inspect"),
            call,
            Message::tool_result("tail", &"z".repeat(8000), false),
            Message::user("continue"),
        ];
        m.update_observed_input_tokens(202_000);
        m.observe_cache_read(Some(200_000));
        let action = m.ensure_context_fits(&history, chat());
        assert!(matches!(action, CompactionAction::BackgroundStarted { .. }));
        settle(&mut m, &history).await;
        let frozen = m.messages_for_api_with(&history);
        assert_eq!(
            serde_json::to_value(frozen).unwrap(),
            serde_json::to_value(&history).unwrap()
        );
        assert!(m.take_compaction_event().is_none());
        m.update_observed_input_tokens(220_000);
        m.ensure_context_fits(&history, chat());
        assert!(m.pending_task.is_some());
        // A late suggestion and an appended turn must be part of the same view.
        let tag = recoverable_tool_tags(&history)[0].0.clone();
        assert_eq!(m.queue_reduction(vec![tag.clone()]), 1);
        history.push(Message::assistant_text("new tail"));
        settle(&mut m, &history).await;
        let event = m.take_compaction_event().unwrap();
        assert_eq!(event.messages_compacted, Some(2));
        let api = m.messages_for_api_with(&history);
        let text = serde_json::to_string(&api).unwrap();
        assert!(text.contains(&tag) && text.contains("new tail") && !text.contains("zzzz"));
        assert!(m.receipts.queue.is_empty() && m.take_compaction_event().is_none());
        assert!(expand_tool_tag(&history, &tag).is_some());
    }

    #[tokio::test]
    async fn adaptive_preview_cross_process() {
        let Ok(phase) = std::env::var("JCODE_TEST_PREVIEW_REPLAY") else {
            let home = tempfile::tempdir().unwrap();
            for step in ["write", "read"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "compaction::route::tests::adaptive_preview_cross_process",
                        "--nocapture",
                    ])
                    .env("JCODE_TEST_PREVIEW_REPLAY", step)
                    .env("JCODE_HOME", home.path())
                    .output()
                    .unwrap();
                assert!(
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "{step}: {output:?}"
                );
                assert!(
                    home.path()
                        .join("cache/compaction-previews")
                        .read_dir()
                        .unwrap()
                        .next()
                        .is_some()
                );
            }
            return;
        };
        let mut m = CompactionManager::with_config(Default::default()).with_budget(100_000);
        assert!(m.compaction_config.adaptive.selective_forgetting);
        m.set_preview_session("durable");
        m.compaction_config.chunk_tokens = 512;
        let h = vec![
            Message::user(&"x".repeat(4096)),
            Message::assistant_text("done"),
            Message::user("next"),
            Message::user("now"),
        ];
        m.update_observed_input_tokens(55000);
        m.begin_cache_pass(&h);
        m.start_adaptive(&h, chat(), phase == "read", None).unwrap();
        settle(&mut m, &h).await;
        assert_eq!(m.compacted_count, if phase == "read" { 2 } else { 0 });
        if phase == "read" {
            let mut other = CompactionManager::with_config(Default::default());
            other.set_preview_session("different");
            other.compaction_config.chunk_tokens = 512;
            other.force_compact_with(&h, chat()).unwrap();
            settle(&mut other, &h).await;
            assert!(other.persisted_state().is_none());
        }
    }
    #[tokio::test]
    async fn legacy_and_shadow_publish_plain_summaries_only() {
        for strategy in ["legacy", "shadow"] {
            let mut m = CompactionManager::with_config(Default::default()).with_budget(100_000);
            m.compaction_config.strategy = strategy.into();
            m.compaction_config.chunk_tokens = 512;
            let h = vec![Message::user(&"x".repeat(2100)); 16];
            m.update_observed_input_tokens(55000);
            m.maybe_start_compaction_with(&h, chat());
            assert_eq!(
                m.pending_trigger.as_deref(),
                (strategy == "shadow").then_some("shadow-preview")
            );
            settle(&mut m, &h).await;
            assert!(m.persisted_state().is_none());
            m.update_observed_input_tokens(85000);
            m.maybe_start_compaction_with(&h, chat());
            settle(&mut m, &h).await;
            let state = m.persisted_state().expect("live legacy summary");
            assert!(state.hierarchy.is_none());
            assert_eq!(m.active_messages(&h).len(), RECENT_TURNS_TO_KEEP);
        }
    }
}
