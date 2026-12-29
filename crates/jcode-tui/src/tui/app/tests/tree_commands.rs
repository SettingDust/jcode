use super::*;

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
    assert!(app.display_messages().iter().any(|m| m.content == "discarded"));

    app.tree.pending = Some(1);
    let kept = crate::protocol::HistoryMessage {
        response_stats: None,
        role: "assistant".into(),
        content: "kept".into(),
        tool_calls: None,
        tool_data: None,
    };
    app.handle_server_event(delta_history_event("ses_tree", vec![kept], None), &mut remote);
    assert_eq!(app.display_messages().len(), 1);
    assert_eq!(app.display_messages()[0].content, "kept");
    app.handle_server_event(delta_history_event("ses_tree", vec![], None), &mut remote);
    assert!(app.display_messages().is_empty());
}
