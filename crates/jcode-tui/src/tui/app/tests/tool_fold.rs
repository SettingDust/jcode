#[test]
fn tool_fold_frame_opens_group_then_result() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let _guard = scroll_render_test_lock();
    let mut app = create_test_app();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 60)).unwrap();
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
    let summary = jcode_tui_markdown::reasoning_line_markup("**Plan search**");
    app.push_display_message(DisplayMessage::assistant(summary));
    app.push_display_message(result("alpha"));
    render_and_snap(&app, &mut terminal);
    app.push_display_message(DisplayMessage::system("KV cache miss: test"));
    app.push_display_message(result("beta"));
    let active = render_and_snap(&app, &mut terminal);
    assert!(active.contains("Plan search") && active.contains("beta.rs"), "{active}");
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
    click(&mut app, &terminal, "read +1");
    let closed = render_and_snap(&app, &mut terminal);
    assert!(
        closed.contains("Thinking")
            && !closed.contains("Plan search")
            && closed.contains("")
            && closed.contains("read +1")
            && closed.contains("inspect code")
            && !closed.contains("output-beta"),
        "{closed}"
    );
    let (col, row) = {
        let buf = terminal.backend().buffer();
        (0..60)
            .find_map(|y| {
                (0..100)
                    .find(|&x| buf[(x, y)].symbol() == "")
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
        calls.contains("  Plan search") && !calls.contains("**Plan search")
            && calls.contains("")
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
    assert_eq!(app.display_messages.last().unwrap().content, "output-beta");
    app.push_display_message(DisplayMessage::assistant("separator"));
    app.push_display_message(DisplayMessage::background_task("still running"));
    let latest = render_and_snap(&app, &mut terminal);
    assert!(latest.contains("beta.rs") && latest.contains("Plan search"), "{latest}");
    click(&mut app, &terminal, "read +1");
    assert!(!render_and_snap(&app, &mut terminal).contains("beta.rs"));
    click(&mut app, &terminal, "read +1");
    render_and_snap(&app, &mut terminal);
    long.tool_data.as_mut().unwrap().intent = Some("Long details".into());
    app.push_display_message(long);
    app.push_display_message(DisplayMessage::system("KV cache miss [low read] turn 2 call 3: 4.35K cached / 20K expected tokens: ~15.6K tokens resent (cause unconfirmed)."));
    render_and_snap(&app, &mut terminal);
    let single = render_and_snap(&app, &mut terminal);
    assert!(
        !single.contains("KV cache miss") && single.contains("long.rs")
            && !single.contains("beta.rs") && !single.contains("Plan search"),
        "{single}"
    );
    click(&mut app, &terminal, "Long details");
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
    // History snapshots include assistant tool names; live events do not.
    let mut edit = result("duplicate");
    let tc = edit.tool_data.as_mut().unwrap();
    tc.name = "edit".into();
    tc.intent = Some("change source".into());
    tc.input = serde_json::json!({"file_path":"fold.txt","old_string":"beforeXYZ","new_string":"afterXYZ"});
    edit.content = "Edited fold.txt".into();
    app.diff_mode = crate::config::DiffDisplayMode::Inline;
    app.display_messages = vec![
        DisplayMessage::user("start here"),
        result("duplicate"),
        DisplayMessage::background_task("reconnected now"),
        DisplayMessage::assistant(jcode_tui_markdown::reasoning_line_markup("First plan"))
            .with_tool_calls(vec!["edit".into()]),
        edit,
        DisplayMessage::assistant(format!("{markup}\nReply visible")),
        result("separate"),
    ];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    let restored = render_and_snap(&app, &mut terminal);
    assert!(
        restored.contains("Reply visible")
            && restored.lines().any(|line| line.contains("╭─") && line.contains("change source") && line.contains("fold.txt"))
            && restored.matches("change source").count() == 1
            && restored.contains("afterXYZ")
            && restored.contains("reconnected now"),
        "{restored}"
    );
    assert!(
        restored.contains('╭') && restored.contains('╰'),
        "{restored}"
    );
    click(&mut app, &terminal, "Thinking");
    let rows = render_and_snap(&app, &mut terminal);
    assert!(
        rows.contains("reconnected now")
            && rows.contains("afterXYZ")
            && rows.contains("First plan")
            && !rows.contains("output-duplicate"),
        "{rows}"
    );
    click(&mut app, &terminal, "Thinking");
    let closed = render_and_snap(&app, &mut terminal);
    assert!(closed.contains("afterXYZ") && closed.contains("Reply visible"));
    let mut spawn = result("spawn");
    let tc = spawn.tool_data.as_mut().unwrap();
    tc.name = "swarm".into();
    tc.input = serde_json::json!({"action":"spawn", "label":"worker", "prompt":"private assignment", "tasks":["run checks"]});
    spawn.content = "Spawned new agent: worker".into();
    app.display_messages.clear();
    app.push_display_message(spawn);
    app.push_display_message(result("other"));
    let row = render_and_snap(&app, &mut terminal);
    assert!(row.contains("swarm +1") && row.contains("other.rs") && !row.contains("private assignment") && !row.contains("Spawned new agent"), "{row}");
    click(&mut app, &terminal, "spawn");
    let details = render_and_snap(&app, &mut terminal);
    assert!(details.contains("private assignment") && details.contains("run checks") && details.contains("Spawned new agent"), "{details}");
    let mut failed = result("bad-target");
    let tc = failed.tool_data.as_mut().unwrap();
    tc.name = "swarm".into();
    tc.input = serde_json::json!({"action":"message", "to_session":"missing"});
    tc.intent = Some("coordinate worker".into());
    failed.content = "Error: Unknown target 'missing'".into();
    let mut sent = failed.clone();
    sent.content = "Message delivered".into();
    sent.tool_data.as_mut().unwrap().intent = Some("confirm worker".into());
    app.display_messages = vec![failed];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    render_and_snap(&app, &mut terminal);
    app.push_display_message(sent);
    let latest = render_and_snap(&app, &mut terminal);
    assert!(latest.contains("swarm +1") && latest.contains("Error")
        && latest.contains("confirm worker") && !latest.contains("Unknown target"), "{latest}");
    app.push_display_message(result("mixed-read"));
    let mixed = render_and_snap(&app, &mut terminal);
    assert!(mixed.contains("swarm +2") && mixed.contains("mixed-read.rs"), "{mixed}");
    app.push_display_message(DisplayMessage::assistant("next step"));
    app.push_display_message(result("later"));
    let history = render_and_snap(&app, &mut terminal);
    assert!(history.contains("swarm +2") && !history.contains("confirm worker")
        && !history.contains("mixed-read.rs"), "{history}");
    click(&mut app, &terminal, "swarm +2");
    let opened = render_and_snap(&app, &mut terminal);
    assert!(opened.contains("confirm worker") && opened.contains("mixed-read.rs"), "{opened}");
    // Start the unrelated wide-character fixture on a fresh test backend.
    terminal.clear().unwrap();
    let mut batch = result("batch");
    let tc = batch.tool_data.as_mut().unwrap();
    tc.name = "batch".into();
    tc.input = serde_json::json!({"tool_calls":[{"tool":"read","parameters":{"file_path":"foo.rs"},"intent":"Inspect fixture"},{"tool":"edit","parameters":{"file_path":"foo.rs","old_string":"oldToken","new_string":"newToken"}}]});
    tc.intent = Some("检查构建最终阶段".into());
    batch.duration_secs = Some(0.888);
    batch.content="--- [1] read ---\nreadPayload\n\n--- [2] edit ---\nEdited foo.rs\n\nCompleted: 2 succeeded, 0 failed".into();
    app.display_messages = vec![result("left"), batch, result("right")];
    app.bump_display_messages_version();
    let view = render_and_snap(&app, &mut terminal);
    assert!(
        view.lines().any(|line| line.replace(' ', "").contains("batch检查构建最终阶段2calls")
            && line.contains("888ms") && line.contains("tok"))
            && !view.contains("Inspect fixture")
            && view.contains("newToken")
            && !view.contains("--- [1]"),
        "{view}"
    );
    click(&mut app, &terminal, "batch");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(tree.contains("Inspect fixture") && !tree.contains("readPayload"), "{tree}");
    click(&mut app, &terminal, "Inspect fixture");
    let child = render_and_snap(&app, &mut terminal);
    assert_eq!(child.matches("readPayload").count(), 1, "{child}");
    assert_eq!(child.matches("newToken").count(), 1, "{child}");

    let mut repeated = result("repeated");
    let tc = repeated.tool_data.as_mut().unwrap();
    tc.name = "functions.batch".into();
    tc.input = serde_json::json!({"tool_calls":[
        {"tool":"read","file_path":"one.rs","intent":"first read"},
        {"tool":"read","file_path":"two.rs","intent":"second read"}
    ]});
    repeated.content = "--- [1] read ---\nfirstPayload\n\n--- [2] read ---\nError: missingFile\n\nCompleted: 1 succeeded, 1 failed".into();
    app.display_messages = vec![repeated];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    render_and_snap(&app, &mut terminal);
    click(&mut app, &terminal, "batch");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(tree.contains("first read") && tree.contains("second read") && !tree.contains("missingFile"), "{tree}");
    click(&mut app, &terminal, "second read");
    let child = render_and_snap(&app, &mut terminal);
    assert!(child.contains("missingFile") && !child.contains("firstPayload"), "{child}");
    let copy = crate::tui::ui::visible_copy_target_for_key('s').expect("failed batch copy");
    assert_eq!(copy.content.as_ref(), app.display_messages[0].content);

    let mut solo = result("solo-batch");
    let tc = solo.tool_data.as_mut().unwrap();
    tc.name = "batch".into();
    tc.input = serde_json::json!({"tool_calls":[{"tool":"read","file_path":"solo.rs"}]});
    solo.content = "--- [1] read ---\nsoloPayload\n\nCompleted: 1 succeeded, 0 failed".into();
    app.display_messages = vec![solo];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    let closed = render_and_snap(&app, &mut terminal);
    assert!(closed.contains("batch ·") && !closed.contains("soloPayload"), "{closed}");
    click(&mut app, &terminal, "solo.rs");
    let opened = render_and_snap(&app, &mut terminal);
    assert_eq!(opened.matches("soloPayload").count(), 1, "{opened}");
    let mut nested = result("nested");
    let tc = nested.tool_data.as_mut().unwrap();
    tc.name = "codemode".into();
    tc.input = serde_json::json!({"code":"return 42"});
    let mut one = nested.clone();
    one.content = format!(
        "result: privateValue\n[codemode calls] {}",
        serde_json::json!({"names":["read"],"total":1,"previews":[{"input":{"file_path":"solo.txt","intent":"inspect solo"},"output":"privateValue","truncated":false}]})
    );
    app.display_messages = vec![one];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    let closed = render_and_snap(&app, &mut terminal);
    assert!(
        closed.contains("codemode ·")
            && closed.contains("inspect solo")
            && !closed.contains("privateValue"),
        "{closed}"
    );
    click(&mut app, &terminal, "inspect solo");
    let opened = render_and_snap(&app, &mut terminal);
    assert_eq!(opened.matches("privateValue").count(), 1, "{opened}");
    assert_eq!(opened.matches("inspect solo").count(), 1);
    nested.content = format!(
        "result: 42\n[codemode calls] {}",
        serde_json::json!({"names":["read","read"],"total":2,"activity":[["returned",5],["error",17]], "previews":[{"input":{"file_path":"a.txt"},"output":"hiddenSibling","truncated":false},{"input":{"file_path":"b.txt","intent":"inspect second"},"output":"missingChildFile","truncated":false}]})
    );
    app.display_messages = vec![result("first"), nested];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    render_and_snap(&app, &mut terminal);
    click(&mut app, &terminal, "codemode");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(
        !tree.contains("#2")
            && tree.contains("inspect second")
            && !tree.contains("missingChildFile")
            && !tree.contains("[codemode calls]"),
        "{tree}"
    );
    click(&mut app, &terminal, "inspect second");
    let child = render_and_snap(&app, &mut terminal);
    assert!(
        child.contains("17ms")
            && child.contains("missingChildFile")
            && !child.contains("hiddenSibling")
            && !child.contains("returned · 5 ms")
            && child.contains("result: 42"),
        "{child}"
    );
    click(&mut app, &terminal, "inspect second");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(tree.contains("a.txt") && !tree.contains("17ms"));
    let mut mixed = result("mixed");
    mixed.tool_data.as_mut().unwrap().name = "codemode".into();
    mixed.content = format!(
        "[codemode] result:\n42\n\n[2 tool calls, 0.1s]\n[codemode calls] {}",
        serde_json::json!({
            "names": ["write", "read"], "total":2, "activity":[["returned",1],["returned",2]],
            "previews":[{"input":{"file_path":"nested.txt","content":"newLine","intent":"save fixture"},"output":"Edited nested.txt","truncated":false},
            {"input":{"file_path":"next.txt"},"output":"nestedOutput","truncated":false}]
        })
    );
    app.display_messages = vec![result("before"), mixed, DisplayMessage::system("KV cache miss: mixed-footer"), result("after")];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    let brief = render_and_snap(&app, &mut terminal);
    assert!(
        brief.contains("newLine") && !brief.contains("next.txt") && !brief.contains("nestedOutput"),
        "{brief}"
    );
    assert!(!brief.contains("• ") && !brief.contains("mixed-footer"), "{brief}");
    assert_eq!(brief.matches("newLine").count(), 1);
    assert_eq!(brief.matches("save fixture").count(), 1, "{brief}");
    click(&mut app, &terminal, "codemode");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(
        tree.contains("newLine")
            && tree.contains("mixed-footer")
            && tree.contains("next.txt")
            && !tree.contains("nestedOutput")
            && !tree.contains("[2 tool calls"),
        "{tree}"
    );
    click(&mut app, &terminal, "next.txt");
    let tree = render_and_snap(&app, &mut terminal);
    assert!(
        tree.contains("newLine") && tree.contains("nestedOutput"),
        "{tree}"
    );
    click(&mut app, &terminal, "codemode");
    let brief = render_and_snap(&app, &mut terminal);
    assert!(
        brief.contains("newLine") && !brief.contains("next.txt") && !brief.contains("nestedOutput"),
        "{brief}"
    );
    app.display_messages = vec![
        result("a"),
        DisplayMessage::system("Continuing all interrupted sessions..."),
        DisplayMessage::error("service_unavailable_error (server_busy)"),
        DisplayMessage::system("Press Ctrl+Y to switch"),
        result("b"),
    ];
    app.expanded_tools.clear();
    app.bump_display_messages_version();
    let screen = render_and_snap(&app, &mut terminal);
    assert_eq!(screen.matches('\u{eab6}').count(), 2, "{screen}");
    assert!(
        screen.matches('╭').count() >= 2 && screen.matches('╰').count() >= 2,
        "{screen}"
    );
    for notice in [
        "Continuing all interrupted sessions",
        "server_busy",
        "Press Ctrl+Y",
    ] {
        assert!(screen.contains(notice), "{screen}");
    }
}
