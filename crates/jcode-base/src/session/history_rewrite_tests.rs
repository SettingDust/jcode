use super::*;

fn fixture() -> Result<(tempfile::TempDir, std::path::PathBuf, Session)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session_rewrite.sqlite3");
    let mut s = Session::create_with_id("session_rewrite".into(), None, None);
    s.add_message(Role::User, Message::user("obsolete").content);
    s.add_message(Role::Assistant, Message::assistant_text("answer").content);
    s.add_message(Role::User, Message::user("remaining").content);
    s.provider_session_id = Some("old".into());
    s.record_replay_display_message("system", None, "obsolete");
    s.record_memory_injection("old".into(), "obsolete".into(), 1, 0, vec![]);
    s.save_sqlite(&path, true)?;
    Ok((dir, path, s))
}

#[test]
fn rewrite_reloads_summary_and_resets_projections() -> Result<()> {
    let (_dir, path, mut s) = fixture()?;
    let removed = s.messages[0].id.clone();
    let replaced = s.messages[1].id.clone();
    let _ = s.provider_message_prefix_hashes();
    let rebuilt = StoredCompactionState {
        hierarchy: None,
        summary_text: "new index".into(),
        openai_encrypted_content: None,
        covers_up_to_turn: 1,
        original_turn_count: 1,
        compacted_count: 1,
    };
    let next = s.prepare_history_rewrite(
        &HashSet::from([removed]),
        &HashMap::from([(replaced.clone(), "short".into())]),
        Some(rebuilt),
    )?;
    s.commit_history_rewrite(next, &path)?;
    assert!(
        s.provider_messages_cache.is_empty() && s.provider_message_prefix_hashes_cache.is_empty()
    );
    let mut loaded = sqlite::read(&path, false)?;
    assert_eq!(loaded.messages.len(), 2);
    assert_eq!(loaded.messages[0].id, replaced);
    assert_eq!(loaded.messages[0].role, Role::Assistant);
    assert!(
        matches!(&loaded.messages[0].content[0], ContentBlock::Text {text, ..} if text == "short")
    );
    assert_eq!(
        loaded.compaction.as_ref().unwrap().summary_text,
        "new index"
    );
    assert!(loaded.replay_events.is_empty() && loaded.memory_injections.is_empty());
    assert!(loaded.provider_session_id.is_none());
    assert_eq!(
        s.provider_message_prefix_hashes(),
        loaded.provider_message_prefix_hashes()
    );
    let next = s.prepare_history_rewrite(&HashSet::from([replaced]), &HashMap::new(), None)?;
    s.commit_history_rewrite(next, &path)?;
    assert!(sqlite::read(&path, false)?.compaction.is_none());
    Ok(())
}

#[test]
fn stale_and_aborted_rewrites_leave_memory_and_disk_intact() -> Result<()> {
    let (_dir, path, mut s) = fixture()?;
    let mut stale = s.clone();
    let remove = HashSet::from([s.messages[0].id.clone()]);
    let prepare =
        |session: &Session| session.prepare_history_rewrite(&remove, &HashMap::new(), None);
    s.add_message(Role::User, Message::user("later").content);
    s.save_sqlite(&path, false)?;
    let next = prepare(&stale)?;
    assert!(stale.commit_history_rewrite(next, &path).is_err());
    assert_eq!(stale.messages.len(), 3);
    let before = serde_json::to_value(sqlite::read(&path, false)?)?;
    rusqlite::Connection::open(&path)?.execute_batch("CREATE TRIGGER fail_write BEFORE INSERT ON snapshot BEGIN SELECT RAISE(ABORT, 'test'); END;")?;
    let next = prepare(&s)?;
    let memory = serde_json::to_value(&s)?;
    assert!(s.commit_history_rewrite(next, &path).is_err());
    assert_eq!(serde_json::to_value(&s)?, memory);
    assert_eq!(serde_json::to_value(sqlite::read(&path, false)?)?, before);
    Ok(())
}

#[test]
fn shared_prefix_and_archived_ids_are_protected() -> Result<()> {
    let (_dir, path, mut s) = fixture()?;
    let mut archived = s.messages[2].clone();
    archived.id = "archived".into();
    s.branches.push(serde_json::from_value(serde_json::json!({
        "id":"branch", "parent":s.messages[1].id, "messages":[archived]
    }))?);
    s.save_sqlite(&path, true)?;
    let branches = serde_json::to_value(&s.branches)?;
    for id in [
        &s.messages[0].id,
        &s.messages[1].id,
        &archived.id,
        "unknown",
    ] {
        assert!(
            s.prepare_history_rewrite(&HashSet::from([id.to_string()]), &HashMap::new(), None)
                .is_err()
        );
        assert!(
            s.prepare_history_rewrite(
                &HashSet::new(),
                &HashMap::from([(id.to_string(), "edit".into())]),
                None
            )
            .is_err()
        );
    }
    let tail = HashSet::from([s.messages[2].id.clone()]);
    let next = s.prepare_history_rewrite(&tail, &HashMap::new(), None)?;
    s.commit_history_rewrite(next, &path)?;
    assert_eq!(
        serde_json::to_value(sqlite::read(&path, false)?.branches)?,
        branches
    );
    Ok(())
}
