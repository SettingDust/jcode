#[test]
fn ssh_timeline_todos_arrive_before_history_and_survive_it() {
    if super::commands_dispatch::ssh_test_runs_in_child(
        "ssh_timeline_todos_arrive_before_history_and_survive_it",
    ) {
        return;
    }
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = None;
    app.resume_session_id = Some("remote-early-todos".into());
    app.onboarding_flow = None;
    app.onboarding_startup_checked = true;
    crate::todo::save_todos(
        "remote-early-todos",
        &[pinned_band_todo(
            "local",
            "Unrelated local todo must not leak",
            "pending",
        )],
    )
    .unwrap();
    assert!(app.pinned_todos_payload_ref().is_none());
    let payload = serde_json::json!({
        "todos": [pinned_band_todo("remote", "Authoritative early remote task", "pending")],
        "plan": {}, "goals": []
    })
    .to_string();
    app.receive_remote_todos("wrong-remote-session".into(), payload.clone());
    assert!(app.remote_todos_payload.is_none());
    let started = std::time::Instant::now();
    app.receive_remote_todos("remote-early-todos".into(), payload);
    assert!(app.pinned_todos_payload_ref().is_none());
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline on"
    ));
    assert!(
        app.remote_session_id.is_none(),
        "todo snapshot must not claim the connection's session"
    );
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    let text = render_and_snap(&app, &mut terminal);
    assert!(text.contains("Authoritative early remote task"), "{text}");
    assert!(!text.contains("Unrelated local todo"), "{text}");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    eprintln!(
        "authoritative pre-History todo rendered in {:?}",
        started.elapsed()
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime_guard = runtime.enter();
    let mut remote = crate::tui::backend::RemoteConnection::dummy();
    let history = serde_json::from_value(serde_json::json!({
        "type": "history", "id": 1, "session_id": "remote-early-todos",
        "messages": [], "mcp_servers": [], "skills": [], "all_sessions": []
    }))
    .unwrap();
    app.handle_server_event(history, &mut remote);
    assert!(app.remote_todos_payload.is_some());
    assert!(
        app.remote_todos_payload
            .as_ref()
            .unwrap()
            .1
            .contains("Authoritative early remote task")
    );
    // An old payload must still be rejected after the session is established.
    app.receive_remote_todos("wrong-remote-session".into(), "{}".into());
    assert!(
        app.remote_todos_payload
            .as_ref()
            .unwrap()
            .1
            .contains("Authoritative early remote task")
    );
    crate::todo::save_todos("remote-early-todos", &[]).unwrap();
}

#[test]
fn timeline_only_shows_public_nodes_and_clears_on_session_reset() {
    let mut app = create_test_app();
    app.is_remote = false;
    let hierarchy = serde_json::json!({"version":2,"covered":1,"tree":{"roots":["n1"],"nodes":{
        "n1":{"start":0,"end":1,"layers":["internal context","private context","Detailed result","Brief outcome"]}
    }}});
    app.session.compaction = Some(std::sync::Arc::new(crate::session::StoredCompactionState {
        hierarchy: Some(hierarchy.to_string()),
        summary_text: "internal prompt".into(),
        openai_encrypted_content: None,
        covers_up_to_turn: 1,
        original_turn_count: 1,
        compacted_count: 1,
    }));
    assert!(super::commands::handle_session_command(&mut app, "/timeline on"));
    let page = app.side_panel.focused_page().unwrap();
    for private in ["context", "prompt", "Detailed result", "Brief outcome"] {
        assert!(!page.content.contains(private));
    }
    let mut feed = crate::timeline_feed::Feed::default();
    feed.current = "release".into();
    feed.objectives.push(crate::timeline_feed::Objective {
        id: feed.current.clone(),
        title: "Release".into(),
        ..Default::default()
    });
    feed.nodes.push(crate::timeline_feed::Node {
        id: "n2".into(),
        objective_id: feed.current.clone(),
        title: "Public result".into(),
        detail: "Public evidence".into(),
        kind: "result".into(),
        ..Default::default()
    });
    app.timeline.browser.refresh(feed);
    for (command, expanded) in [("/timeline expand", true), ("/timeline collapse", false)] {
        assert!(super::commands::handle_session_command(&mut app, command));
        let page = app.side_panel.focused_page().unwrap();
        assert!(page.content.contains("Public result"));
        assert_eq!(app.timeline.browser.open, expanded);
        assert_eq!(page.content.contains("S 来源"), expanded);
        assert!(page.content.contains("Q 引用"));
        assert!(!page.content.contains("context") && !page.content.contains("prompt"));
    }
    super::commands_review::clear_side_panel_for_new_session(&mut app);
    assert!(!app.todos_view_enabled());
    assert!(app.todos_view_markdown.is_empty());
}

#[test]
fn timeline_hidden_does_not_restore_legacy_chat_cards() {
    let _render = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.set_todos_view_enabled(false, false);
    let items = vec![pinned_band_todo("a", "Old progress card", "pending")];
    app.push_display_message(DisplayMessage::todos(
        serde_json::to_string(&items).unwrap(),
    ));
    for name in ["todo", "timeline"] {
        let mut result = DisplayMessage::system(serde_json::to_string(&items).unwrap());
        result.role = "tool".into();
        result.tool_data = Some(crate::message::ToolCall {
            name: name.into(),
            ..Default::default()
        });
        app.push_display_message(result);
    }
    let mut report = DisplayMessage::system("Old completion card");
    report.title = Some("Todo completion".into());
    app.push_display_message(report);
    app.push_display_message(DisplayMessage::system("Normal activity"));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 32)).unwrap();
    terminal
        .draw(|frame| crate::tui::ui::draw(frame, &app))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("Normal activity"), "{text}");
    assert!(
        !text.contains("Old progress card") && !text.contains("Old completion card"),
        "{text}"
    );
}

#[test]
fn timeline_renders_remote_plan_and_follows_until_manual_scroll() {
    let _render = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("timeline-remote".into());
    let mut todos: Vec<_> = (0..30)
        .map(|i| pinned_band_todo(&i.to_string(), "Finished step", "completed"))
        .collect();
    todos.push(pinned_band_todo("live", "Current step", "in_progress"));
    todos.push(pinned_band_todo("future", "Next step", "pending"));
    let payload = serde_json::json!({"todos":todos,"plan":{"title":"Timeline test"},"goals":[]});
    app.receive_remote_todos("timeline-remote".into(), payload.to_string());
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline on"
    ));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 28)).unwrap();
    terminal
        .draw(|frame| crate::tui::ui::draw(frame, &app))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    for label in ["Timeline test", "94%", "Current step", "Next step"] {
        assert!(text.contains(label), "{label} missing: {text}")
    }
    assert!(crate::tui::ui::last_diff_pane_effective_scroll() > 0);
    app.side_pane_scroll_by(-2);
    assert!(!app.diff_pane_auto_scroll);
    let pos = app.diff_pane_scroll;
    app.refresh_todos_view_now();
    assert_eq!(app.diff_pane_scroll, pos);
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline live"
    ));
    assert!(app.diff_pane_auto_scroll);
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline off"
    ));
    assert!(!app.timeline_visible());
}

#[test]
fn ssh_todos_command_renders_remote_timeline() {
    if super::commands_dispatch::ssh_test_runs_in_child("ssh_todos_command_renders_remote_timeline")
    {
        return;
    }
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("remote-render-test".into());
    assert!(super::commands_dispatch::dispatch_local_command(
        &mut app,
        "/todos card"
    ));
    assert!(app.remote_todos_refresh_due());
    assert!(
        !app.remote_todos_refresh_due(),
        "refresh requests are throttled"
    );
    app.receive_remote_todos("remote-render-test".into(), serde_json::json!({
        "todos": [{"id":"remote-task", "content":"Cloud todo visible", "priority":"high", "status":"pending"}],
        "plan": {}, "goals": []
    }).to_string());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    terminal
        .draw(|frame| crate::tui::ui::draw(frame, &app))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("Timeline"), "{text}");
    assert!(!app.display_messages.iter().any(|m| m.role == "todos"));
    assert!(text.contains("Cloud todo visible"), "{text}");
    assert!(!text.contains("unavailable in SSH"), "{text}");
}

#[test]
fn remote_todos_render_and_refresh_without_reading_local_todos() {
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("cloud-todos-test".into());
    let payload = |status: &str| {
        serde_json::json!({
        "todos": [{"id":"cloud-only", "content":"Remote task", "priority":"high", "status":status}],
        "plan": {}, "goals": []
    }).to_string()
    };
    app.receive_remote_todos("cloud-todos-test".into(), payload("pending"));
    app.set_todos_view_enabled(true, true);
    assert!(app.todos_view_markdown.contains("Remote task"));
    assert_eq!(app.timeline.progress, Some(0));
    app.receive_remote_todos("cloud-todos-test".into(), payload("completed"));
    assert_eq!(app.timeline.progress, Some(100));
    assert!(app.todos_view_markdown.contains("Remote task"));

    // Late replies and cached state from the old session must not leak.
    app.remote_session_id = Some("another-cloud-session".into());
    app.receive_remote_todos("cloud-todos-test".into(), payload("pending"));
    app.refresh_todos_view_now();
    assert!(!app.todos_view_markdown.contains("Remote task"));
}

#[test]
fn gateway_lane_status_uses_live_worker_rows_and_ignores_stale_samples() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.is_remote = true;
    app.onboarding_flow = None;
    app.onboarding_startup_checked = true;
    app.push_display_message(DisplayMessage::system("Start the hosted plan"));
    let id = "hosted-live-worker-card";
    app.remote_session_id = Some(id.into());
    let parser = "gateway-swarm:::parser";
    let proofs = "gateway-swarm:::proofs";
    let lane = |name: &str, owner: &str| {
        let mut a = pinned_band_todo(name, "Check files", "in_progress");
        a.stage = Some(1);
        a.group = Some(name.into());
        a.assigned_to = Some(owner.into());
        a
    };
    let mut card = serde_json::json!({
        "todos":[lane("parser", parser), lane("proofs", proofs)], "plan":{}, "goals":[],
        "workers":{(parser):"running", (proofs):"running:Run tests"},
        "worker_live":{
            (parser):{"phase":"thinking", "elapsed_ms":12300, "input_tokens":12000, "output_tokens":456, "output_tps_milli":12500},
            (proofs):{"phase":"running_tool", "elapsed_ms":7000, "tool_name":"bash", "tool_intent":"Run tests"}
        }
    });
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 32)).unwrap();
    assert!(super::commands::handle_session_command(
        &mut app,
        "/workers on"
    ));
    for phase in ["thinking", "streaming"] {
        card["worker_live"][parser]["phase"] = phase.into();
        assert!(app.receive_remote_todos(id.into(), card.to_string()));
        // TestBackend leaves an extra blank cell after a double-width emoji.
        let text = render_and_snap(&app, &mut terminal)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for label in [
            "🦊 parser",
            "🐼 proofs",
            phase,
            "12s",
            "↑12000 ↓456",
            "12.5 tps",
            "bash",
            "Run tests",
            "7s",
        ] {
            assert!(text.contains(label), "missing {label}: {text}");
        }
        assert!(!text.contains("gateway-swarm:::") && !text.contains("Check files"));
    }
    card["workers"][parser] = "stopped".into();
    assert!(app.receive_remote_todos(id.into(), card.to_string()));
    let text = render_and_snap(&app, &mut terminal);
    assert!(
        text.contains("Stopped") && !text.contains("12.5 tps"),
        "{text}"
    );
    app.disconnect_todo_workers();
    let text = render_and_snap(&app, &mut terminal);
    assert!(
        !text.contains("Run tests") && !text.contains("Stopped"),
        "{text}"
    );
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline live"
    ));
    let text = render_and_snap(&app, &mut terminal);
    assert!(
        !text.contains("Run tests") && text.contains("Check files"),
        "{text}"
    );
    assert!(!crate::tui::TuiState::has_live_todo_worker(&app));
}

#[test]
fn gateway_lane_status_updates_agents_only_and_clears_on_disconnect() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.is_remote = true;
    app.onboarding_flow = None;
    app.onboarding_startup_checked = true;
    app.push_display_message(DisplayMessage::system("Start the hosted plan"));
    let id = "hosted-worker-card";
    app.remote_session_id = Some(id.into());
    let worker = "gateway-swarm:::test";
    let mut a = pinned_band_todo("a", "Verify changes", "in_progress");
    a.stage = Some(1);
    a.group = Some("checks".into());
    a.assigned_to = Some(worker.into());
    let mut b = pinned_band_todo("b", "Release", "pending");
    b.stage = Some(2);
    let mut card = serde_json::json!({"todos": [a, b], "plan": {}, "goals": []});
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 30)).unwrap();
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline live"
    ));
    // Pending tasks show their owner in expanded mode.
    assert!(super::commands::handle_session_command(&mut app, "/timeline expand"));
    for (status, task_status, label) in [
        ("", "pending", ""),
        ("running", "pending", "Running"),
        ("running", "in_progress", "Running"),
        ("running:  Check: UI\nextra", "in_progress", "Check: UI"),
        ("running: ", "in_progress", "Running"),
        ("running:Test", "in_progress", "Test"),
        ("failed", "in_progress", "Failed"),
        ("stopped", "in_progress", "Stopped"),
        ("completed", "in_progress", "Worker finished"),
        ("running", "in_progress", "Running"),
        ("disconnect", "in_progress", ""),
    ] {
        if status == "disconnect" {
            app.disconnect_todo_workers();
        } else {
            if !status.is_empty() {
                card["workers"] = serde_json::json!({(worker): status});
            }
            card["todos"][0]["status"] = task_status.into();
            assert!(app.receive_remote_todos(id.into(), card.to_string()));
        }
        let tasks = render_and_snap(&app, &mut terminal)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(tasks.contains("Verify changes"), "{tasks}");
        assert!(!tasks.contains("gateway-swarm:::"), "{tasks}");
        if !label.is_empty() {
            assert!(tasks.contains("🦊 checks"), "{tasks}");
            assert!(!tasks.contains(label), "{status}: {tasks}");
        }
        assert!(super::commands::handle_session_command(
            &mut app,
            "/workers on"
        ));
        assert_eq!(app.side_panel.focused_page().unwrap().id, "session_agents");
        let text = render_and_snap(&app, &mut terminal)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            !text.contains("Verify changes") && text.contains(label),
            "{status}: {text}"
        );
        if !label.is_empty() {
            assert!(text.contains("🦊 checks"), "{text}");
        }
        assert_eq!(text.contains("Running"), label == "Running", "{text}");
        assert!(super::commands::handle_session_command(
            &mut app,
            "/timeline live"
        ));
        assert_eq!(app.side_panel.focused_page().unwrap().id, "session_todos");
        assert!(!text.contains("extra") && !text.contains("gateway-swarm:::"));
        assert_eq!(
            crate::tui::TuiState::has_live_todo_worker(&app),
            status.starts_with("running")
        );
        assert_eq!(
            app.todos_view_markdown.contains("◇ Verify changes"),
            task_status == "pending"
        );
    }
}

#[test]
fn workers_page_is_ephemeral_and_preserves_live_timeline() {
    use super::commands::handle_session_command;
    use crate::side_panel::SidePanelPageSource;
    use crate::tui::TimelineView;

    let mut app = create_test_app();
    app.is_remote = false;
    assert!(handle_session_command(&mut app, "/timeline off"));
    assert!(handle_session_command(&mut app, "/workers on"));
    let page = app.side_panel.focused_page().unwrap();
    assert_eq!(page.id, "session_agents");
    assert_eq!(page.title, "Agents");
    assert_eq!(page.source, SidePanelPageSource::Ephemeral);
    assert!(!app.todos_view_enabled());
    assert!(!app.side_panel.pages.iter().any(|p| p.id == "session_todos"));
    assert!(handle_session_command(&mut app, "/workers off"));
    assert!(
        !app.side_panel
            .pages
            .iter()
            .any(|p| p.id == "session_agents")
    );
    assert!(!app.todos_view_enabled());

    assert!(handle_session_command(&mut app, "/timeline reports"));
    for (command, focused) in [
        ("/workers on", "session_agents"),
        ("/timeline on", "session_todos"),
        ("/timeline agents", "session_agents"),
    ] {
        assert!(handle_session_command(&mut app, command));
        assert_eq!(app.timeline.view, TimelineView::Live, "{command}");
        assert_eq!(app.side_panel.focused_page().unwrap().id, focused);
        for id in ["session_todos", "session_agents"] {
            let count = app.side_panel.pages.iter().filter(|p| p.id == id).count();
            assert_eq!(count, 1, "{command}: {id}");
        }
    }
    assert!(handle_session_command(&mut app, "/workers off"));
    assert!(app.todos_view_enabled());
    assert_eq!(app.timeline.view, TimelineView::Live);
    assert!(
        !app.side_panel
            .pages
            .iter()
            .any(|p| p.id == "session_agents")
    );
    assert!(handle_session_command(&mut app, "/workers on"));
    assert!(handle_session_command(&mut app, "/clear"));
    assert!(!app.todos_view_enabled());
    for page in &app.side_panel.pages {
        assert!(!matches!(
            page.id.as_str(),
            "session_agents" | "session_todos"
        ));
    }
}
