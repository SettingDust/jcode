#[test]
fn tool_fold_frame_opens_group_then_result() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let _guard = scroll_render_test_lock();
    let mut app = create_test_app();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 36)).unwrap();
    let result = |id: &str| {
        DisplayMessage::tool(
            format!("output-{id}"),
            crate::message::ToolCall {
                id: id.into(),
                name: "read".into(),
                input: serde_json::json!({"file_path":format!("{id}.rs")}),
                intent: Some("inspect code".into()),
                thought_signature: None,
            },
        )
    };
    app.push_display_message(result("alpha"));
    render_and_snap(&app, &mut terminal);
    app.push_display_message(result("beta"));
    let closed = render_and_snap(&app, &mut terminal);
    assert!(
        closed.contains("read +1")
            && closed.contains("inspect code")
            && !closed.contains("output-beta"),
        "{closed}"
    );
    let click = |app: &mut App,
                 terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
                 needle: &str| {
        let buf = terminal.backend().buffer();
        for row in 0..buf.area().height {
            let text = (0..buf.area().width)
                .map(|col| buf[(col, row)].symbol())
                .collect::<String>();
            if text.contains(needle) {
                let column = (0..buf.area().width)
                    .find(|&col| matches!(buf[(col, row)].symbol(), "▸" | "▾"))
                    .unwrap();
                app.handle_mouse_event(MouseEvent {
                    kind: MouseEventKind::Up(MouseButton::Left),
                    column,
                    row,
                    modifiers: crossterm::event::KeyModifiers::NONE,
                });
                return;
            }
        }
        panic!("missing {needle}");
    };
    click(&mut app, &terminal, "read +1");
    let calls = render_and_snap(&app, &mut terminal);
    assert!(
        calls.contains("beta.rs") && !calls.contains("output-beta"),
        "{calls}"
    );
    click(&mut app, &terminal, "beta.rs");
    let detail = render_and_snap(&app, &mut terminal);
    assert!(
        detail.contains("output-beta") && !detail.contains("output-alpha"),
        "{detail}"
    );
    click(&mut app, &terminal, "read +1");
    assert!(!render_and_snap(&app, &mut terminal).contains("output-beta"));
    assert_eq!(app.display_messages.last().unwrap().content, "output-beta");
}
