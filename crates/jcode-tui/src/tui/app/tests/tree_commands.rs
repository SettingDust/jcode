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
