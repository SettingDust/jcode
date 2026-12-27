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

    struct Fake(Mutex<String>, Mutex<Option<String>>);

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
            prompt: &str,
            instruction: &str,
        ) -> Result<(String, jcode_provider_core::SimpleCompletionUsage)> {
            if self.model() == "retry" && !instruction.contains("Previous output invalid") {
                return Ok(("{}".into(), Default::default()));
            }
            if self.model() == "merge" {
                assert!(instruction.starts_with("Merge"));
                let inputs: serde_json::Value = serde_json::from_str(prompt).unwrap();
                assert_eq!(inputs.as_array().unwrap().len(), 5);
                assert_eq!(inputs[0]["id"], "n1");
                assert_eq!(inputs[0]["metadata"]["constraints"][0], "no push");
                assert_eq!(inputs[0]["summary"], "detail");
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
            Arc::new(Self(Mutex::new(self.model()), Default::default()))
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
        Arc::new(Fake(Mutex::new("chat".into()), Default::default()))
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
    async fn malformed_retry_then_merge_complete_children() {
        let p = chat();
        p.set_model("retry").unwrap();
        let digest = tiers::summarize(p.clone(), &[Message::user("local only")], None)
            .await
            .unwrap();
        let mut index = tree::Tree::default();
        for i in 0..5 {
            index.push(i, i + 1, digest.clone());
        }
        p.set_model("merge").unwrap();
        index.fold(p, 8192).await.unwrap();
        assert_eq!(index.len(), 6);
        let (m0, m1) = index.render(0);
        assert!(m1.is_empty() && m0.contains("no push") && m0.contains("gist"));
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
    async fn adaptive_publish_restore_and_rebuild() {
        let mut manager = CompactionManager::new();
        manager.compaction_config.strategy = "adaptive".into();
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
    async fn compaction_replay_shadow_publish_and_stale_source() {
        for (preview, edit) in [(true, false), (false, false), (false, true)] {
            let mut manager = CompactionManager::new();
            manager.compaction_config.strategy =
                if preview { "shadow" } else { "hierarchical" }.into();
            manager.compaction_config.keep_recent_turns = 2;
            let mut history = vec![
                Message::user(&"x".repeat(4096)),
                Message::assistant_text("done"),
                Message::user("next"),
                Message::user("now"),
            ];
            manager.start_stage(&history, chat(), true).unwrap();
            if edit {
                history[0] = Message::user("different");
            }
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while manager.pending_task.is_some() {
                    tokio::task::yield_now().await;
                    manager.check_and_apply_compaction_with(&history);
                }
            })
            .await
            .unwrap();
            if preview || edit {
                assert!(manager.persisted_state().is_none());
            } else {
                let state = manager.persisted_state().unwrap();
                assert_eq!(state.compacted_count, 2);
                let restored_index: serde_json::Value =
                    serde_json::from_str(state.hierarchy.as_ref().unwrap()).unwrap();
                assert_eq!(restored_index["tree"]["nodes"]["n1"]["end"], 2);
                assert!(state.summary_text.contains("[M1]"));
                assert!(state.summary_text.contains("no push"));
                let mut restored = CompactionManager::new();
                restored.restore_persisted_state(&state, history.len());
                assert_eq!(restored.active_messages(&history).len(), 2);
            }
        }
    }
}
