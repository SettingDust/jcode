use super::*;

#[test]
fn consecutive_dms_show_both_messages_without_toggle_targets() {
    let _render_lock = scroll_render_test_lock();
    let mut app = create_test_app();
    app.display_messages = vec![
        DisplayMessage::user("hi"),
        DisplayMessage::swarm(
            "DM from sheep",
            jcode_tui_messages::encode_collapsible_swarm_content(
                "First preview",
                "First private agent message.",
            ),
        ),
        DisplayMessage::swarm("DM from fox", "Second private agent message."),
    ];
    prepare_open_process(&mut app, 1);
    app.scroll_offset = 0;
    app.auto_scroll_paused = false;
    app.is_processing = false;
    app.status = ProcessingStatus::Idle;
    app.session.short_name = Some("test".to_string());
    let backend = ratatui::backend::TestBackend::new(90, 30);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let screen = render_and_snap(&app, &mut terminal);
    assert!(screen.contains("First private agent message"), "{screen}");
    assert!(screen.contains("Second private agent message"), "{screen}");
    assert!(!screen.contains(['', '']), "{screen}");
    assert!(!app.toggle_swarm_message_expand(1));
    assert!(!app.toggle_swarm_message_expand(2));
}
