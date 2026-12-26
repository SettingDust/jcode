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
    let mut long = result("long");
    long.content = "long output\n".repeat(80);
    let summary = jcode_tui_markdown::reasoning_line_markup("Plan search");
    app.push_display_message(DisplayMessage::assistant(summary));
    app.push_display_message(result("alpha"));
    render_and_snap(&app, &mut terminal);
    app.push_display_message(result("beta"));
    let closed = render_and_snap(&app, &mut terminal);
    assert!(
        closed.contains("Thinking")
            && !closed.contains("Plan search")
            && closed.contains("\u{eab6}")
            && closed.contains("read +1")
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
                let column = text.find(needle).unwrap();
                let column = unicode_width::UnicodeWidthStr::width(&text[..column]) as u16 + 2;
                for kind in [
                    MouseEventKind::Down(MouseButton::Left),
                    MouseEventKind::Up(MouseButton::Left),
                ] {
                    app.handle_mouse_event(MouseEvent {
                        kind,
                        column,
                        row,
                        modifiers: crossterm::event::KeyModifiers::NONE,
                    });
                }
                return;
            }
        }
        panic!("missing {needle}");
    };
    let (col, row) = {
        let buf = terminal.backend().buffer();
        (0..36)
            .find_map(|y| {
                (0..100)
                    .find(|&x| buf[(x, y)].symbol() == "\u{eab6}")
                    .map(|x| (x, y))
            })
            .unwrap()
    };
    assert!(app.update_tool_fold_hover(col + 6, row));
    assert!(!app.update_tool_fold_hover(col + 7, row));
    render_and_snap(&app, &mut terminal);
    assert!(
        terminal.backend().buffer()[(col, row)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    assert!(app.update_tool_fold_hover(0, 0));
    render_and_snap(&app, &mut terminal);
    assert!(
        !terminal.backend().buffer()[(col, row)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    click(&mut app, &terminal, "read +1");
    let calls = render_and_snap(&app, &mut terminal);
    assert!(
        calls.contains("Plan search")
            && calls.contains("\u{eab4}")
            && calls.contains("beta.rs")
            && !calls.contains("output-beta"),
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
    app.push_display_message(DisplayMessage::system("separator"));
    long.tool_data.as_mut().unwrap().intent = Some("Long details".into());
    app.push_display_message(long);
    render_and_snap(&app, &mut terminal);
    click(&mut app, &terminal, "Long details");
    render_and_snap(&app, &mut terminal);
    click(&mut app, &terminal, "long.rs");
    let long_view = render_and_snap(&app, &mut terminal);
    assert!(long_view.contains("long.rs") && long_view.contains("long output"));
    click(&mut app, &terminal, "long.rs");
    assert!(!app.auto_scroll_paused);
    app.display_messages.clear();
    app.bump_display_messages_version();
    let markup = jcode_tui_markdown::reasoning_line_markup("Check sources");
    app.push_display_message(DisplayMessage::assistant(format!(
        "{markup}\nPublic answer"
    )));
    let mixed = render_and_snap(&app, &mut terminal);
    assert!(
        mixed.contains("Public answer") && !mixed.contains("Check sources"),
        "{mixed}"
    );
    click(&mut app, &terminal, "Thinking");
    let opened = render_and_snap(&app, &mut terminal);
    assert!(
        opened.contains("Check sources") && opened.matches("Public answer").count() == 1,
        "{opened}"
    );
}
