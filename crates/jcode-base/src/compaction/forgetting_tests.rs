use super::*;

#[test]
fn protect_incomplete_evidence_and_side_effects() {
    for (tool, receipt, allowed) in [
        ("read", "file contents", true),
        ("read", "pending approval", false),
        ("read", "[truncated]", false),
        ("terminal", "done", false),
        ("swarm", "ready", false),
    ] {
        let mut s = Session::create_with_id("session_guard".into(), None, None);
        s.add_message(Role::User, Message::user("request").content);
        s.add_message(
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                name: tool.into(),
                id: "call".into(),
                input: serde_json::json!({}),
                thought_signature: None,
            }],
        );
        s.add_message(
            Role::User,
            Message::tool_result("call", receipt, false).content,
        );
        s.add_message(Role::Assistant, Message::assistant_text("done").content);
        assert_eq!(closed(&s.messages), allowed, "{tool} {receipt}");
        s.messages[2].content = Message::tool_result("call", receipt, true).content;
        assert!(!closed(&s.messages));
        s.messages.remove(2);
        assert!(!closed(&s.messages));
    }
}

#[test]
fn rewrite_rebases_survivors_and_drops_frozen_material() {
    let mut tree = tree::Tree::default();
    for (start, end, body) in [(0, 2, "discard-me"), (2, 6, "merge-me"), (6, 8, "keep-me")] {
        tree.push(
            start,
            end,
            tiers::Digest {
                meta: Default::default(),
                layers: std::array::from_fn(|_| body.to_owned()),
            },
        );
    }
    tree.adaptive(8192, true, false, false);
    let changes = HashMap::from([((0, 2), None), ((2, 6), Some("merged".to_owned()))]);
    assert_eq!(tree.rewrite(&changes), Some(4));
    assert!(tree.valid(4));
    assert_eq!(tree.p2(0, 2), Some("merged"));
    assert_eq!(tree.p2(2, 4), Some("keep-me"));
    let serialized = serde_json::to_string(&tree).unwrap();
    for removed in ["discard-me", "merge-me", "\"n1\""] {
        assert!(!serialized.contains(removed));
    }
    assert!(serialized.contains("n2") && serialized.contains("n3"));
}

#[test]
fn protected_units_never_become_proposals() {
    let mut tree = tree::Tree::default();
    for field in ["constraints", "openTasks", "decisions", "userObservations"] {
        let mut json = serde_json::to_value(tiers::Metadata::default()).unwrap();
        json[field] = serde_json::json!(["keep"]);
        let mut meta: tiers::Metadata = serde_json::from_value(json).unwrap();
        meta.retention = Retention::Obsolete;
        let start = tree.len() * 2;
        tree.push(
            start,
            start + 2,
            tiers::Digest {
                meta,
                layers: Default::default(),
            },
        );
    }
    assert!(tree.suggestions().is_empty());
}

#[test]
fn selective_forgetting_sqlite_roundtrip() -> Result<()> {
    // Config and session caches are process-wide. Keep the entire fixture private.
    const CHILD: &str = "JCODE_TEST_FORGETTING_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir()?;
        std::fs::write(
            home.path().join("config.toml"),
            "[session]\nbackend = 'sqlite'\n",
        )?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["selective_forgetting_sqlite_roundtrip", "--nocapture"])
            .current_dir(home.path())
            .env(CHILD, home.path())
            .env("JCODE_HOME", home.path())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .status()?;
        assert!(status.success());
        assert!(home.path().join("completed").is_file());
        return Ok(());
    }

    let home = std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
    assert_eq!(crate::storage::jcode_dir()?, home);
    for (name, action, expected) in [
        ("obsolete", Retention::Obsolete, Some(2)),
        ("summary", Retention::Summarize, Some(0)),
        ("denied", Retention::Memorized, None),
    ] {
        let id = format!("session_{name}_1700000000000_123456789abcdef0");
        let path = crate::session::session_path(&id)?;
        assert_eq!(path, home.join("sessions").join(format!("{id}.sqlite3")));
        let mut session = Session::create_with_id(id.clone(), None, None);
        let question = "old request ".repeat(32);
        for (role, text) in [
            (Role::User, question.as_str()),
            (Role::Assistant, "old answer"),
            (Role::User, "recent request"),
            (Role::Assistant, "recent answer"),
        ] {
            session.add_message(
                role,
                vec![ContentBlock::Text {
                    text: text.to_owned(),
                    cache_control: None,
                }],
            );
        }
        let mut index: hierarchy::Index = serde_json::from_value(serde_json::json!({
            "version": 2, "covered": 2, "legacy": "",
            "tree": {"nodes": {}, "roots": []}
        }))?;
        index.tree.push(
            0,
            2,
            tiers::Digest {
                layers: std::array::from_fn(|_| "old digest".to_owned()),
                meta: tiers::Metadata::default(),
            },
        );
        index.snapshot = work::snapshot(&session.provider_messages()[..2]);
        session.compaction = Some(
            StoredCompactionState {
                hierarchy: Some(serde_json::to_string(&index)?),
                summary_text: "published history".into(),
                openai_encrypted_content: None,
                covers_up_to_turn: 2,
                original_turn_count: 2,
                compacted_count: 2,
            }
            .into(),
        );
        session.save()?;
        let mut session = Session::load(&id)?;
        let ids: Vec<_> = session.messages.iter().map(|m| m.id.clone()).collect();
        let mut cfg = crate::config::CompactionConfig::default();
        cfg.strategy = "adaptive".into();
        cfg.keep_recent_turns = 1;
        cfg.adaptive.selective_forgetting = true;
        let mut manager = CompactionManager::with_config(cfg.clone());
        manager.restore_persisted_stored_state_with(
            session.compaction.as_deref().unwrap(),
            &session.messages,
        );
        manager.retention_key = Some(hierarchy::fingerprint(&session.provider_messages()[..2])?);
        manager.retention.push((0, 2, action));
        let checked = std::cell::Cell::new(false);
        let result = manager.apply_selective_forgetting(&mut session, |_, text| {
            assert_eq!(text, question);
            checked.set(true);
            false
        })?;
        assert_eq!(checked.get(), action == Retention::Memorized);
        assert_eq!(result, expected);
        assert!(manager.retention.is_empty() && manager.retention_key.is_none());
        assert_eq!(
            manager.apply_selective_forgetting(&mut session, |_, _| true)?,
            None
        );

        let mut loaded = Session::load(&id)?;
        assert!(manager.persisted_state_matches(loaded.compaction.as_deref()));
        let removed = expected.unwrap_or(0);
        for current in [&session, &loaded] {
            let actual: Vec<_> = current.messages.iter().map(|m| m.id.clone()).collect();
            assert_eq!(actual, &ids[removed..]);
            let tail = &current.messages[2 - removed..];
            assert_eq!(plain(&tail[0], Role::User), Some("recent request"));
            assert_eq!(plain(&tail[1], Role::Assistant), Some("recent answer"));
            if removed == 2 {
                assert!(current.compaction.is_none());
                continue;
            }
            let state = current.compaction.as_deref().unwrap();
            assert_eq!(state.compacted_count, 2);
            let (user, answer) = if expected == Some(0) {
                assert_ne!(state.summary_text, "published history");
                (
                    "[Compacted historical exchange]",
                    "[Historical summary]\nold digest",
                )
            } else {
                assert_eq!(state.summary_text, "published history");
                (question.as_str(), "old answer")
            };
            assert_eq!(plain(&current.messages[0], Role::User), Some(user));
            assert_eq!(plain(&current.messages[1], Role::Assistant), Some(answer));
        }
        if let Some(state) = loaded.compaction.as_deref() {
            let mut restored = CompactionManager::with_config(cfg);
            restored.restore_persisted_stored_state_with(state, &loaded.messages);
            assert_eq!(
                restored.apply_selective_forgetting(&mut loaded, |_, _| true)?,
                None
            );
        }
    }
    std::fs::write(home.join("completed"), b"ok")?;
    Ok(())
}
