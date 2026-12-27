use super::*;

#[test]
fn anthropic_effort_defaults_to_low() {
    let config = ProviderConfig::default();
    assert_eq!(config.anthropic_reasoning_effort.as_deref(), Some("low"));
    let parsed: ProviderConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed.anthropic_reasoning_effort.as_deref(), Some("low"));
}

#[test]
fn proactive_floor_defaults_and_legacy_config() {
    let config = CompactionConfig::default();
    assert_eq!(config.reactive_threshold, 0.80);
    assert_eq!(config.reactive_threshold_tokens, 400_000);
    assert_eq!(config.proactive_floor, 0.40);
    assert_eq!(config.proactive_floor_tokens, 150_000);
    let parsed: CompactionConfig = serde_json::from_str(r#"{"proactive_floor":0.15}"#).unwrap();
    assert_eq!(parsed.proactive_floor, 0.15);
    assert_eq!(parsed.proactive_floor_tokens, 150_000);
    assert_eq!(parsed.reactive_threshold, 0.80);
    assert_eq!(parsed.reactive_threshold_tokens, 400_000);
}

#[test]
fn per_provider_compaction_thresholds_override_globals_case_insensitively() {
    let parsed: CompactionConfig = serde_json::from_str(
        r#"{
            "reactive_threshold": 0.80,
            "reactive_threshold_tokens": 400000,
            "providers": {
                "gemini": {
                    "reactive_threshold_tokens": 300000,
                    "max_context_tokens": 500000
                }
            }
        }"#,
    )
    .unwrap();

    assert_eq!(
        parsed.effective_reactive_threshold_tokens(Some("Gemini")),
        300_000
    );
    assert_eq!(
        parsed.effective_reactive_threshold_tokens(Some("gemini")),
        300_000
    );
    assert_eq!(parsed.effective_reactive_threshold(Some("Gemini")), 0.80);
    assert_eq!(parsed.effective_max_context_tokens(Some("Gemini")), 500_000);

    // Other providers inherit global defaults
    assert_eq!(
        parsed.effective_reactive_threshold_tokens(Some("Claude")),
        400_000
    );
    assert_eq!(parsed.effective_max_context_tokens(Some("Claude")), 0);
    assert_eq!(parsed.effective_reactive_threshold_tokens(None), 400_000);
}

#[test]
fn explicit_reasoning_display_is_distinguishable_from_the_legacy_fallback() {
    // Front-ends (the desktop) apply their own default only when the user
    // has not chosen one, so this flag must not be true just because
    // `show_thinking` happens to be set.
    let mut display = DisplayConfig {
        reasoning_display: None,
        show_thinking: true,
        ..DisplayConfig::default()
    };
    assert!(!display.has_explicit_reasoning_display());
    assert_eq!(display.reasoning_display(), ReasoningDisplayMode::Full);

    display.set_reasoning_display(ReasoningDisplayMode::Current);
    assert!(display.has_explicit_reasoning_display());
    assert_eq!(display.reasoning_display(), ReasoningDisplayMode::Current);
    assert!(
        display.show_thinking,
        "any active display mode must keep reasoning requested from the provider"
    );

    display.set_reasoning_display(ReasoningDisplayMode::Off);
    assert!(display.has_explicit_reasoning_display());
    assert!(!display.show_thinking);
}

#[test]
fn compaction_legacy_defaults() {
    let c: CompactionConfig = serde_json::from_str(r#"{"reactive_threshold":0.7}"#).unwrap();
    assert_eq!(c.mode, CompactionMode::Reactive);
    assert!(c.model.is_none());
    assert_eq!(c.chunk_tokens, 8192);
    assert_eq!(c.target_ratio, 0.25);
    assert_eq!(c.keep_recent_turns, 2);
    assert_eq!(c.summary_timeout_secs, 120);
}

#[test]
fn compaction_migrates_strategy_and_ignores_merge_model() {
    for strategy in ["legacy", "hierarchical", "shadow", "adaptive"] {
        let value = serde_json::json!({"mode":"proactive","model":"p/a",
            "chunk_tokens":4096,"target_ratio":0.375,"keep_recent_turns":3,"summary_timeout_secs":60});
        let mut input = value.clone();
        input["strategy"] = strategy.into();
        input["merge_model"] = "".into();
        let c: CompactionConfig = serde_json::from_value(input).unwrap();
        let out = serde_json::to_value(c).unwrap();
        let expected = if strategy == "hierarchical" {
            "adaptive"
        } else {
            strategy
        };
        assert_eq!(out["strategy"], expected);
        assert!(out.get("merge_model").is_none());
        for (key, expected) in value.as_object().unwrap() {
            assert_eq!(&out[key.as_str()], expected);
        }
    }
}

#[test]
fn compaction_adaptive_defaults_and_overrides() {
    let old: CompactionConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(old.strategy, "adaptive");
    let a = old.adaptive;
    assert_eq!(a.cache_ttl_secs, 1500);
    assert_eq!(a.execute_threshold, 0.65);
    assert_eq!(a.force_threshold, 0.88);
    assert!(a.persist_previews);
    assert_eq!(a.prepare_threshold, 0.5);
    assert!(a.tool_reduction && a.agent_reduction && a.cache_aware && a.decay && a.archive);

    let config: CompactionConfig = serde_json::from_value(serde_json::json!({
        "merge_model": "p/b",
        "adaptive": {"prepare_threshold": 0.25, "archive": false,
            "execute_threshold": 0.6, "force_threshold": 0.9,
            "cache_ttl_secs": 42, "persist_previews": false}
    }))
    .unwrap();
    let out = serde_json::to_value(config).unwrap();
    assert_eq!(out["adaptive"]["prepare_threshold"], 0.25);
    let parsed: CompactionConfig = serde_json::from_value(out.clone()).unwrap();
    assert_eq!(parsed.adaptive.execute_threshold, 0.6);
    assert_eq!(parsed.adaptive.force_threshold, 0.9);
    assert_eq!(parsed.adaptive.cache_ttl_secs, 42);
    assert!(!parsed.adaptive.persist_previews);
    assert_eq!(out["adaptive"]["archive"], false);
    assert_eq!(out["adaptive"]["decay"], true);
}

#[test]
fn compaction_rejects_unknown_strategy_and_invalid_cache_settings() {
    for input in [
        r#"{"strategy":"unknown"}"#,
        r#"{"strategy":""}"#,
        r#"{"adaptive":{"cache_ttl_secs":0}}"#,
        r#"{"adaptive":{"cache_ttl_secs":-1}}"#,
        r#"{"adaptive":{"persist_previews":"true"}}"#,
    ] {
        assert!(
            serde_json::from_str::<CompactionConfig>(input).is_err(),
            "{input}"
        );
    }
}

#[test]
fn compaction_adaptive_invalid_threshold() {
    for field in ["prepare_threshold", "execute_threshold", "force_threshold"] {
        for threshold in [-0.1, 0.0, 1.0, 1.1] {
            let input = serde_json::json!({"adaptive": {(field): threshold}});
            let err = serde_json::from_value::<CompactionConfig>(input).unwrap_err();
            assert!(
                err.to_string()
                    .contains(&format!("compaction.adaptive.{field}"))
            );
        }
    }
}

#[test]
fn compaction_invalid_settings() {
    for input in [
        r#"{"mode":"unknown"}"#,
        r#"{"model":" "}"#,
        r#"{"chunk_tokens":0}"#,
        r#"{"target_ratio":0}"#,
        r#"{"target_ratio":1}"#,
        r#"{"summary_timeout_secs":0}"#,
    ] {
        assert!(
            serde_json::from_str::<CompactionConfig>(input).is_err(),
            "{input}"
        );
    }
}
