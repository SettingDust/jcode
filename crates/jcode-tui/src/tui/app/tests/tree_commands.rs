use super::*;

#[test]
fn tree_jump_positions_duplicate_without_rewinding_or_consuming_draft() {
    let _lock = scroll_render_test_lock();
    crate::perf::pin_full_profile_for_tests();
    let mut app = create_test_app();
    app.session.replace_messages(Vec::new());
    app.clear_display_messages();
    for i in 0..60 {
        let text = if i == 12 || i == 47 {
            "REPEATED".to_string()
        } else {
            format!("label{i:02}")
        };
        app.session.add_message(
            Role::User,
            vec![ContentBlock::Text {
                text: text.clone(),
                cache_control: None,
            }],
        );
        app.push_display_message(DisplayMessage::user(text));
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 26)).unwrap();
    render_and_snap(&app, &mut terminal);
    app.input = "/tree 13".into();
    app.submit_input();
    app.input = "untouched".into();
    app.cursor_pos = 3;
    app.handle_key(KeyCode::Char('o'), KeyModifiers::empty())
        .unwrap();
    assert_eq!(app.active_tree_jump(), Some((12, true)));
    render_and_snap(&app, &mut terminal);
    assert!(app.reconcile_tree_jump());
    let chat = anchored_chat_area(&terminal);
    assert!(
        chat.contains("REPEATED") && chat.contains("label13"),
        "{chat}"
    );
    assert!(!chat.contains("label48"));
    assert_eq!((app.input.as_str(), app.cursor_pos), ("untouched", 3));
    assert_eq!(app.session.rewind_target_count(), 60);
    assert!(app.auto_scroll_paused);
    app.jump_to_bottom();
    assert!(app.active_tree_jump().is_none());
}

#[test]
fn tree_jump_opens_tool_body_in_completed_group() {
    let _lock = scroll_render_test_lock();
    crate::perf::pin_full_profile_for_tests();
    let mut app = create_test_app();
    app.clear_display_messages();
    for i in 0..4 {
        if i == 3 {
            app.push_display_message(DisplayMessage::assistant("next"));
        }
        app.push_display_message(DisplayMessage::tool(
            format!("receipt{i}\nsecond{i}\nthird{i}"),
            crate::message::ToolCall {
                id: format!("call{i}"),
                name: "read".into(),
                input: serde_json::json!({"file_path":"test.rs"}),
                intent: None,
                thought_signature: None,
            },
        ));
    }
    for i in 0..40 {
        app.push_display_message(DisplayMessage::assistant(format!("filler{i}")));
    }
    app.tree_snapshot = Some(std::sync::Arc::new(
        serde_json::json!({"session":app.session.id,"revision":"rev","entries":[{"id":"e","role":"read","toolId":"call1"}]}),
    ));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 36)).unwrap();
    render_and_snap(&app, &mut terminal);
    app.send_tree_command(serde_json::json!({"op":"jump","id":"e","revision":"rev","session":app.session.id,"requestId":"render"}));
    assert_eq!(app.tree.receipt["state"], "accepted");
    assert_eq!(app.active_tree_jump(), Some((1, true)));
    render_and_snap(&app, &mut terminal);
    let chat = anchored_chat_area(&terminal);
    assert!(chat.contains("receipt1"), "{chat}");
    app.reconcile_tree_jump();
    assert_eq!(app.tree.receipt["state"], "done");
}

#[test]
fn tree_command_receipt_correlates_rejections_and_remote_completion() {
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("s".into());
    let request = |id| serde_json::json!({"op":"list","requestId":id,"session":"s"});
    let mut expired = request("expired");
    expired["expiresAt"] = serde_json::json!(1);
    app.send_tree_command(expired);
    assert!(app.tree.queued.is_none());
    assert_eq!(app.tree.receipt["state"], "error");
    app.send_tree_command(request("first"));
    assert_eq!(app.tree.receipt["state"], "accepted");
    app.send_tree_command(request("second"));
    assert_eq!(
        app.herdr_panels.borrow().tree_rejection["requestId"],
        "second"
    );
    assert_eq!(app.tree.queued.take().unwrap()["requestId"], "first");
    app.receive_tree(serde_json::json!({"tree":{"session":"s","revision":"v1"}}));
    assert_eq!(app.tree.receipt["state"], "done");
    assert_eq!(app.tree.receipt["requestId"], "first");
    app.send_tree_command(request("third"));
    app.tree.queued.take();
    app.tree_error("failure".into());
    assert_eq!(app.tree.receipt["state"], "error");
    assert_eq!(app.tree.receipt["message"], "failure");
}

#[test]
fn tree_jump_remote_is_local_and_rejects_wrong_revision_or_branch() {
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("sess".into());
    app.clear_display_messages();
    app.push_display_message(DisplayMessage::assistant("answer"));
    app.tree_snapshot = Some(std::sync::Arc::new(
        serde_json::json!({"session":"sess","revision":"v1","entries":[{"id":"msg","role":"assistant","text":"answer"}],"branches":[{"id":"old"}]}),
    ));
    for (revision, id) in [("stale", "msg"), ("v1", "old"), ("v1", "msg")] {
        app.send_tree_command(serde_json::json!({"op":"jump","revision":revision,"id":id}));
        assert!(app.tree.queued.is_none());
        assert_eq!(
            app.active_tree_jump().is_some(),
            revision == "v1" && id == "msg"
        );
    }
}

#[test]
fn tree_and_rewind_locate_before_refilling_the_selected_prompt() {
    for command in ["/tree 2", "/rewind 2"] {
        let mut app = create_test_app();
        app.session.replace_messages(Vec::new());
        for text in ["first", "第二条消息", "last"] {
            app.session.add_message(
                Role::User,
                vec![ContentBlock::Text {
                    text: text.into(),
                    cache_control: None,
                }],
            );
        }
        app.input = command.into();
        app.submit_input();
        assert_eq!(app.session.rewind_target_count(), 3);
        app.handle_key(KeyCode::Enter, KeyModifiers::empty())
            .unwrap();
        assert_eq!(app.session.rewind_target_count(), 3);
        app.handle_key(KeyCode::Enter, KeyModifiers::empty())
            .unwrap();
        assert_eq!(app.input, "第二条消息", "{command}");
        assert_eq!(app.cursor_pos, app.input.len());
        assert_eq!(app.session.rewind_target_count(), 1);
    }
}

#[test]
fn double_escape_opens_tree_only_after_two_empty_prompts() {
    let mut app = create_test_app();
    app.input = "draft".into();
    app.cursor_pos = app.input.len();
    for _ in 0..2 {
        app.handle_key(KeyCode::Esc, KeyModifiers::empty()).unwrap();
        assert!(app.tree_snapshot.is_none());
    }
    app.handle_key(KeyCode::Esc, KeyModifiers::empty()).unwrap();
    assert!(app.tree_snapshot.is_some());
}

#[test]
fn tree_command_help_and_completion_preserve_aliases() {
    let app = create_test_app();
    assert_eq!(app.command_help("tree"), app.command_help("rewind"));
    assert!(app.command_help("tree").unwrap().contains("/rewind undo"));
    assert!(
        app.get_suggestions_for("/tre")
            .iter()
            .any(|(cmd, _)| cmd == "/tree")
    );
    assert_eq!(app.get_suggestions_for("/rewind un")[0].0, "/rewind undo");
    assert!(app.get_suggestions_for("/tree 0").is_empty());
}

#[test]
fn tree_history_replaces_loaded_chat_even_at_root() {
    let mut app = create_test_app();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let mut remote = crate::tui::backend::RemoteConnection::dummy();
    app.is_remote = true;
    app.remote_session_id = Some("ses_tree".into());
    remote.set_session_id("ses_tree".into());
    remote.mark_history_loaded();
    app.push_display_message(DisplayMessage::user("discarded".to_string()));
    app.tree.replacing = true;
    app.tree.pending = Some(2);
    app.handle_server_event(delta_history_event("ses_tree", vec![], None), &mut remote);
    assert!(
        app.display_messages()
            .iter()
            .any(|m| m.content == "discarded")
    );

    app.tree.pending = Some(1);
    let kept = crate::protocol::HistoryMessage {
        source_message_id: None,
        response_stats: None,
        role: "assistant".into(),
        content: "kept".into(),
        tool_calls: None,
        tool_data: None,
    };
    app.handle_server_event(
        delta_history_event("ses_tree", vec![kept], None),
        &mut remote,
    );
    assert_eq!(app.display_messages().len(), 1);
    assert_eq!(app.display_messages()[0].content, "kept");
    app.handle_server_event(delta_history_event("ses_tree", vec![], None), &mut remote);
    assert!(app.display_messages().is_empty());
}
