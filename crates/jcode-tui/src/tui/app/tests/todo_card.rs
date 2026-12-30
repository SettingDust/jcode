// Timeline and legacy command compatibility.

include!("todo_card_remote.rs");

#[test]
fn timeline_command_focuses_sidebar_and_returns_to_chat_on_close() {
    let mut app = create_test_app();
    app.diff_mode = crate::config::DiffDisplayMode::Inline;
    for (command, open) in [
        ("/timeline", true),
        ("/timeline", false),
        ("/timeline on", true),
        ("/timeline off", false),
    ] {
        assert!(super::commands::handle_session_command(&mut app, command));
        assert_eq!(app.timeline_visible(), open, "{command}");
        assert_eq!(app.diff_pane_focus, open, "{command}");
    }
}

#[test]
fn timeline_auto_open_keeps_chat_focus_until_explicit_on() {
    let mut app = create_test_app();
    app.set_todos_view_enabled(true, false);
    assert!(app.timeline_visible());
    assert!(!app.diff_pane_focus);
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline on"
    ));
    assert!(app.diff_pane_focus);
}

#[test]
fn todos_command_requires_a_token_boundary() {
    let mut app = create_test_app();
    assert!(!super::todos_view::handle_todos_view_command(
        &mut app,
        "/todos-custom-skill"
    ));
}

#[test]
fn timeline_toggle_opens_and_closes_without_chat_messages() {
    let mut app = create_test_app();
    app.toggle_timeline();
    assert!(app.timeline_visible());
    app.toggle_timeline();
    assert!(!app.timeline_visible());
    assert!(!app.display_messages.iter().any(|m| m.role == "todos"));
}

#[test]
fn timeline_reopens_once_and_preserves_later_activity() {
    let mut app = create_test_app();
    app.toggle_timeline();
    app.push_display_message(DisplayMessage::system("later activity".to_string()));
    app.toggle_timeline();
    app.toggle_timeline();
    assert!(app.timeline_visible());
    assert_eq!(
        app.display_messages.last().unwrap().content,
        "later activity"
    );
    let id = app.side_panel.focused_page_id.as_ref().unwrap();
    assert_eq!(
        app.side_panel.pages.iter().filter(|p| &p.id == id).count(),
        1
    );
}

#[test]
fn todos_commands_only_control_timeline() {
    let mut app = create_test_app();

    assert!(super::commands::handle_session_command(&mut app, "/todos"));
    assert!(!app.display_messages.iter().any(|m| m.role == "todos"));
    assert!(app.timeline_visible());

    for command in ["/todos card", "/todos pin", "/todos pin on"] {
        assert!(super::commands::handle_session_command(&mut app, command));
        assert!(app.timeline_visible());
        assert!(!app.display_messages.iter().any(|m| m.role == "todos"));
    }
    assert!(super::commands::handle_session_command(
        &mut app,
        "/todos pin off"
    ));
    assert!(!app.todos_view_enabled());
}

#[test]
fn todo_alias_shows_timeline() {
    let mut app = create_test_app();
    assert!(super::commands::handle_session_command(&mut app, "/todo"));
    assert!(app.timeline_visible());
}

#[test]
fn timeline_refreshes_when_todos_change() {
    let _env_lock = crate::storage::lock_test_env();
    let mut app = create_test_app();
    let session_id = app.session.id.clone();

    let todo = |content: &str, status: &str| crate::todo::TodoItem {
        lane_after: None,
        lane_owner: None,
        id: "t1".to_string(),
        content: content.to_string(),
        status: status.to_string(),
        priority: "high".to_string(),
        group: None,
        confidence: Some(crate::todo::ConfidenceState::Plausible),
        completion_confidence: None,
        confidence_history: Vec::new(),
        waiting_reason: None,
        requires_user_auth: None,
        waiting_on: Vec::new(),
        blocked_by: Vec::new(),
        assigned_to: None,
        stage: None,
        details: None,
    };

    crate::todo::save_todos(&session_id, &[todo("write the card", "pending")]).unwrap();
    app.set_todos_view_enabled(true, true);
    assert!(app.todos_view_markdown.contains("write the card"));
    assert_eq!(app.timeline.progress, Some(0));
    assert!(!app.refresh_todos_view_if_needed());

    crate::todo::save_todos(&session_id, &[todo("write the card", "completed")]).unwrap();
    app.timeline.checked = None;
    assert!(app.refresh_todos_view_if_needed());
    assert_eq!(app.timeline.progress, Some(100));
    assert!(app.todos_view_markdown.contains("write the card"));

    // Cleanup the persisted todo file for this throwaway session.
    let _ = crate::todo::save_todos(&session_id, &[]);
}

#[test]
fn timeline_refreshes_when_goal_scores_change() {
    let _env_lock = crate::storage::lock_test_env();
    let mut app = create_test_app();
    let session_id = app.session.id.clone();
    let todos = [crate::todo::TodoItem {
        lane_after: None,
        lane_owner: None,
        id: "t1".to_string(),
        content: "render scores".to_string(),
        status: "in_progress".to_string(),
        priority: "high".to_string(),
        group: None,
        confidence: Some(crate::todo::ConfidenceState::Plausible),
        completion_confidence: None,
        confidence_history: Vec::new(),
        waiting_reason: None,
        requires_user_auth: None,
        waiting_on: Vec::new(),
        blocked_by: Vec::new(),
        assigned_to: None,
        stage: None,
        details: None,
    }];
    let goal = |state| crate::todo::TodoGoal {
        group: None,
        closed_feedback_loop: Some(state),
        feedback_loop: Some("inspect the frame".to_string()),
        delivery_state: Some(crate::todo::DeliveryState::PartiallyDelivered),
        ..Default::default()
    };

    let plan = crate::todo::TodoPlan {
        user_intention: Some("keep the plan state visible".to_string()),
        understands_user_intent: Some(crate::todo::IntentUnderstanding::Partial),
        ..Default::default()
    };

    crate::todo::save_todos(&session_id, &todos).unwrap();
    crate::todo::save_goals(&session_id, &[goal(crate::todo::FeedbackLoopState::Usable)]).unwrap();
    crate::todo::save_plan(&session_id, &plan).unwrap();
    app.set_todos_view_enabled(true, true);
    assert_eq!(app.timeline.title, "keep the plan state visible");
    let before = app.todos_view_rendered_hash;
    crate::todo::save_goals(&session_id, &[goal(crate::todo::FeedbackLoopState::Strong)]).unwrap();
    app.timeline.checked = None;
    assert!(app.refresh_todos_view_if_needed());
    assert_ne!(app.todos_view_rendered_hash, before);

    let _ = crate::todo::save_todos(&session_id, &[]);
    let _ = crate::todo::save_goals(&session_id, &[]);
    let _ = crate::todo::save_plan(&session_id, &crate::todo::TodoPlan::default());
}

/// Simple todo used by the pinned-band tests.
fn pinned_band_todo(id: &str, content: &str, status: &str) -> crate::todo::TodoItem {
    crate::todo::TodoItem {
        lane_after: None,
        lane_owner: None,
        id: id.to_string(),
        content: content.to_string(),
        status: status.to_string(),
        priority: "high".to_string(),
        group: None,
        confidence: Some(crate::todo::ConfidenceState::Plausible),
        completion_confidence: None,
        confidence_history: Vec::new(),
        waiting_reason: None,
        requires_user_auth: None,
        waiting_on: Vec::new(),
        blocked_by: Vec::new(),
        assigned_to: None,
        stage: None,
        details: None,
    }
}

/// RAII guard for the JCODE_PIN_TODOS env override used by the band tests.
struct PinTodosEnvGuard;

impl PinTodosEnvGuard {
    fn enable() -> Self {
        crate::env::set_var("JCODE_PIN_TODOS", "1");
        // jcode-base's config cache throttles env re-checks (the zero
        // interval under cfg!(test) applies only when jcode-base itself is
        // the crate under test), so force a reload or a sibling test's
        // JCODE_PIN_TODOS state leaks into this one for up to 500ms.
        crate::config::invalidate_config_cache();
        Self
    }

    fn disable() -> Self {
        crate::env::set_var("JCODE_PIN_TODOS", "0");
        crate::config::invalidate_config_cache();
        Self
    }
}

impl Drop for PinTodosEnvGuard {
    fn drop(&mut self) {
        crate::env::remove_var("JCODE_PIN_TODOS");
        // See enable(): flush the removal too, so later tests that expect
        // pin_todos off do not observe this test's stale cached config.
        crate::config::invalidate_config_cache();
    }
}

#[test]
fn legacy_pin_setting_does_not_restore_a_live_band_on_resume() {
    let _env_lock = crate::storage::lock_test_env();
    let session_id = create_test_app().session.id.clone();
    crate::todo::save_todos(
        &session_id,
        &[pinned_band_todo("t1", "Saved work", "pending")],
    )
    .unwrap();
    for enabled in [false, true] {
        let _pin = if enabled {
            PinTodosEnvGuard::enable()
        } else {
            PinTodosEnvGuard::disable()
        };
        let resumed = App::new_for_remote(Some(session_id.clone()));
        assert!(resumed.pinned_todos_payload.is_none());
        assert!(resumed.pinned_todos_payload_ref().is_none());
    }
    crate::todo::save_todos(&session_id, &[]).unwrap();
}

#[test]
fn session_todos_and_swarm_plan_are_not_info_widget_data() {
    let _env_lock = crate::storage::lock_test_env();
    let mut app = create_test_app();
    let session_id = app.session.id.clone();
    let content = "PLAN_INFO_MUST_NOT_APPEAR";
    crate::todo::save_todos(
        &session_id,
        &[pinned_band_todo("t1", content, "in_progress")],
    )
    .unwrap();
    // The private list remains available to transcript cards and tools.
    assert_eq!(
        crate::todo::load_todos(&session_id).unwrap()[0].content,
        content
    );
    app.set_todos_view_enabled(true, true);
    assert!(app.todos_view_markdown.contains(content));
    let assert_no_plan = |app: &App| {
        let info = app.info_widget_data();
        assert!(!format!("{info:?}").contains(content));
        assert!(
            info.available_widgets()
                .iter()
                .all(|kind| { !matches!(kind.as_str(), "todos" | "plan") })
        );
    };
    assert_no_plan(&app);
    app.swarm_enabled = true;
    app.swarm_plan_items = vec![crate::plan::PlanItem {
        id: "task-1".into(),
        content: content.into(),
        status: "running".into(),
        priority: "high".into(),
        subsystem: None,
        file_scope: Vec::new(),
        blocked_by: Vec::new(),
        assigned_to: None,
    }];
    assert_no_plan(&app);
    assert_eq!(app.swarm_plan_items[0].content, content);
    crate::todo::save_todos(&session_id, &[]).unwrap();
    invalidate_todos_cache(&session_id);
}

#[test]
fn pinned_todos_are_omitted_from_info_widgets() {
    let _env_lock = crate::storage::lock_test_env();
    let _pin = PinTodosEnvGuard::enable();
    let app = create_test_app();
    let session_id = app.session.id.clone();
    crate::todo::save_todos(
        &session_id,
        &[pinned_band_todo("t1", "only in pinned band", "pending")],
    )
    .unwrap();

    let info = app.info_widget_data();
    assert!(
        info.available_widgets()
            .iter()
            .all(|kind| !matches!(kind.as_str(), "todos" | "plan"))
    );
    assert!(!format!("{info:?}").contains("only in pinned band"));

    crate::todo::save_todos(&session_id, &[]).unwrap();
}

#[test]
fn timeline_hides_todo_tool_messages_without_a_pinned_band() {
    let _env_lock = crate::storage::lock_test_env();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    let session_id = app.session.id.clone();
    crate::todo::save_todos(
        &session_id,
        &[pinned_band_todo("pinned", "PINNED_ONLY", "in_progress")],
    )
    .unwrap();
    assert!(super::commands::handle_session_command(
        &mut app,
        "/timeline on"
    ));
    assert!(app.pinned_todos_payload_ref().is_none());
    app.display_messages = vec![
        DisplayMessage::tool(
            "duplicate todo transcript card",
            crate::message::ToolCall {
                id: "todo-tool".to_string(),
                name: "todo".to_string(),
                input: serde_json::json!({"todos": []}),
                intent: None,
                thought_signature: None,
            },
        ),
        DisplayMessage::tool(
            "ordinary tool remains visible",
            crate::message::ToolCall {
                id: "read-tool".to_string(),
                name: "read".to_string(),
                input: serde_json::json!({"file_path": "README.md"}),
                intent: None,
                thought_signature: None,
            },
        ),
    ];
    app.bump_display_messages_version();
    app.session.short_name = Some("test".to_string());
    let backend = ratatui::backend::TestBackend::new(160, 40);
    let mut terminal = ratatui::Terminal::new(backend).expect("failed to create test terminal");
    let transcript = render_and_snap(&app, &mut terminal);
    assert!(!transcript.contains("duplicate todo transcript card"));
    assert!(app.timeline_visible());
    let _ = crate::todo::save_todos(&session_id, &[]);
}

#[test]
fn pinned_todo_band_renders_below_sticky_prompt_with_separator() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.is_replay = true;
    app.pinned_todos_payload = Some(
        serde_json::json!({"todos": [pinned_band_todo("t1", "pinned band item", "in_progress")]})
            .to_string(),
    );
    assert!(app.pinned_todos_payload_ref().is_some());

    app.display_messages = vec![
        DisplayMessage {
            source_message_id: None,
            role: "user".to_string(),
            content: "kick off the work".to_string(),
            tool_calls: vec![],
            duration_secs: None,
            title: None,
            tool_data: None,
        },
        DisplayMessage {
            source_message_id: None,
            role: "assistant".to_string(),
            content: App::build_scroll_test_content(0, 40, None),
            tool_calls: vec![],
            duration_secs: None,
            title: None,
            tool_data: None,
        },
    ];
    app.bump_display_messages_version();
    app.scroll_offset = 0;
    app.auto_scroll_paused = false;
    app.is_processing = false;
    app.streaming.streaming_text.clear();
    app.status = ProcessingStatus::Idle;
    app.session.short_name = Some("test".to_string());

    let backend = ratatui::backend::TestBackend::new(60, 16);
    let mut terminal = ratatui::Terminal::new(backend).expect("failed to create test terminal");

    app.auto_scroll_paused = true;
    let top_text = render_and_snap(&app, &mut terminal);
    assert!(
        top_text
            .lines()
            .take(6)
            .any(|row| row.contains("pinned band item")),
        "pinned todo should remain visible at the top of scrollback, got:\n{}",
        top_text
    );

    app.auto_scroll_paused = false;
    let text = render_and_snap(&app, &mut terminal);

    let first_rows = text.lines().take(6).collect::<Vec<_>>();
    let prompt_row = first_rows
        .iter()
        .position(|row| row.contains("kick off the work"))
        .expect("sticky prompt should be visible");
    let todo_row = first_rows
        .iter()
        .position(|row| row.contains("pinned band item"))
        .expect("pinned todo should be visible");
    assert!(
        prompt_row < todo_row,
        "pinned todo band should render below the sticky prompt, got:\n{}",
        text
    );
    assert!(
        first_rows[todo_row + 1].contains("────") && !first_rows[prompt_row + 1].contains("────"),
        "expected a separator below the todo band, got:\n{}",
        text
    );
}

#[test]
fn pinned_todo_band_uses_full_width_on_wide_terminals() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    let long_item = format!("wide pinned item {} END", "x".repeat(140));
    app.is_replay = true;
    app.pinned_todos_payload = Some(
        serde_json::json!({"todos": [pinned_band_todo("t1", &long_item, "in_progress")]})
            .to_string(),
    );

    let width = 200u16;
    let (lines, _) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, width, 40);
    let row = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .find(|row| row.contains("wide pinned item"))
        .expect("pinned todo item row");
    assert!(
        row.contains("END"),
        "pinned todo should use the full terminal width instead of the 100-column cap, got: {row:?}"
    );
}

#[test]
fn background_tasks_render_in_widget_data_not_the_pinned_band() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.session.short_name = Some("test".to_string());
    app.push_display_message(DisplayMessage::assistant("ordinary transcript content"));
    app.upsert_running_background_task("running".to_string(), "cargo test".to_string(), Some(42.0));
    app.finish_background_task(
        "failed".to_string(),
        "integration tests".to_string(),
        crate::tui::BackgroundTaskRowStatus::Failed,
    );

    let info = crate::tui::TuiState::info_widget_data(&app)
        .background_info
        .expect("session task rows should feed the background widget");
    assert_eq!(
        info.rows
            .iter()
            .map(|row| row.task_id.as_str())
            .collect::<Vec<_>>(),
        vec!["running", "failed"]
    );

    let backend = ratatui::backend::TestBackend::new(80, 20);
    let mut terminal = ratatui::Terminal::new(backend).expect("failed to create test terminal");
    let rendered = render_and_snap(&app, &mut terminal);
    assert!(
        !rendered.contains(" bg cargo test") && !rendered.contains(" bg integration tests"),
        "background tasks must not render in the pinned todo band:\n{rendered}"
    );
    assert!(!rendered.contains("Background task started"));
    assert!(!rendered.contains("Background task progress"));
    assert!(!rendered.contains("Background task completed"));
}

#[test]
fn background_task_rows_retain_the_most_recently_active_tasks() {
    let mut app = create_test_app();
    for i in 0..10 {
        app.upsert_running_background_task(format!("t{i}"), format!("task {i}"), None);
    }
    app.upsert_running_background_task("t0".to_string(), "task 0 again".to_string(), Some(50.0));

    let ids = app
        .background_task_rows_ref()
        .iter()
        .map(|row| row.task_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 8);
    assert_eq!(ids.last(), Some(&"t0"));
    assert!(!ids.contains(&"t1") && !ids.contains(&"t2"));
}

#[test]
fn indeterminate_background_update_preserves_last_known_percent() {
    let mut app = create_test_app();
    app.upsert_running_background_task("build".to_string(), "cargo build".to_string(), Some(42.0));

    // A later phase-only parser update carries no percentage. It should update
    // activity/label state without resetting the visible bar to zero.
    app.upsert_running_background_task("build".to_string(), "Compiling jcode".to_string(), None);

    let row = app
        .background_task_rows_ref()
        .iter()
        .find(|row| row.task_id == "build")
        .expect("background row should remain present");
    assert_eq!(row.percent, Some(42.0));
    assert_eq!(row.label, "Compiling jcode");
}

#[test]
fn completed_background_tasks_clear_after_they_stop_being_relevant() {
    let mut app = create_test_app();
    app.finish_background_task(
        "failed".to_string(),
        "integration tests".to_string(),
        crate::tui::BackgroundTaskRowStatus::Failed,
    );
    app.upsert_running_background_task("running".to_string(), "cargo test".to_string(), None);
    app.finish_background_task(
        "done".to_string(),
        "release build".to_string(),
        crate::tui::BackgroundTaskRowStatus::Completed,
    );

    app.background_task_rows
        .iter_mut()
        .find(|row| row.task_id == "done")
        .unwrap()
        .completed_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(13));

    assert!(app.prune_irrelevant_background_tasks());
    assert_eq!(
        app.background_task_rows_ref()
            .iter()
            .map(|row| row.task_id.as_str())
            .collect::<Vec<_>>(),
        vec!["failed", "running"],
        "completed tasks expire, failed tasks stay until acted on"
    );
    assert!(!app.prune_irrelevant_background_tasks());
}

#[test]
fn clicking_pinned_todo_more_row_expands_the_band() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.pinned_todos_expanded = false;
    crate::tui::ui::viewport::set_pinned_todo_more_area_for_test(Some(ratatui::layout::Rect {
        x: 2,
        y: 4,
        width: 20,
        height: 1,
    }));

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 8,
        row: 4,
        modifiers: KeyModifiers::NONE,
    });

    assert!(app.pinned_todos_expanded);
    let _pin = PinTodosEnvGuard::enable();
    app.is_replay = true;
    app.pinned_todos_payload = Some(
        serde_json::json!({"todos": [
            pinned_band_todo("active", "Current task", "in_progress")
        ]})
        .to_string(),
    );
    let (lines, control) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, 80, 30);
    let control = control.expect("expanded band needs a collapse control");
    assert!(lines[control].to_string().contains("Collapse todos"));
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 8,
        row: 4,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.pinned_todos_expanded);
    let (lines, control) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, 80, 30);
    assert!(control.is_none());
    assert!(
        !lines
            .iter()
            .any(|line| line.to_string().contains("Collapse todos"))
    );
    crate::tui::ui::viewport::set_pinned_todo_more_area_for_test(None);
}

#[test]
fn replay_pinned_todo_card_expands_historical_tasks() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.session.short_name = Some("test".to_string());
    let todos = vec![
        pinned_band_todo("done", "Finished task", "completed"),
        pinned_band_todo("active", "Current task", "in_progress"),
        pinned_band_todo("next", "Queued task", "pending"),
    ];
    app.is_replay = true;
    app.pinned_todos_expanded = true;
    app.pinned_todos_payload = Some(serde_json::json!({"todos": todos}).to_string());
    app.push_display_message(DisplayMessage::assistant("ordinary transcript content"));
    for width in [40, 80, 120] {
        let (lines, _) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, width, 40);
        let rendered = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Finished task", "Current task", "Queued task"] {
            assert!(rendered.contains(label), "missing {label}:\n{rendered}");
        }
        assert!(rendered.contains("Collapse todos"), "{rendered}");
    }
}

#[test]
fn replay_band_shows_stage_grid_and_recorded_swarm_agents() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    let mut a = pinned_band_todo("a", "stage one alpha", "in_progress");
    a.stage = Some(1);
    a.group = Some("alpha lane".into());
    a.assigned_to = Some("session_skunk_1792409785894_1068c05fb6cec63b".into());
    let mut b = pinned_band_todo("b", "stage one beta", "completed");
    b.stage = Some(1);
    b.group = Some("beta lane".into());
    b.assigned_to = Some("session_raccoon_1792409785942_de9eb8af240e42b7".into());
    let mut c = pinned_band_todo("c", "stage two gamma", "pending");
    c.stage = Some(2);
    app.is_replay = true;

    // Live member status exactly as the server sends it.
    app.remote_swarm_members = vec![
        serde_json::from_value(serde_json::json!({
            "session_id": "session_skunk_1792409785894_1068c05fb6cec63b",
            "friendly_name": "skunk", "status": "running", "status_age_secs": 7,
            "todo_items": [{"content": "count", "status": "in_progress",
                "tool_intents": [{"tool_name": "bash", "intent": "counting to 40", "status": "running"}]}]
        }))
        .unwrap(),
        serde_json::from_value(serde_json::json!({
            "session_id": "session_raccoon_1792409785942_de9eb8af240e42b7",
            "friendly_name": "raccoon", "status": "completed"
        }))
        .unwrap(),
    ];
    let agents: Vec<_> = app
        .remote_swarm_members
        .iter()
        .map(crate::tui::ui::TodoCardAgent::from_member)
        .collect();
    app.pinned_todos_payload =
        Some(serde_json::json!({"todos": [a, b, c], "agents": agents}).to_string());
    app.display_messages = vec![DisplayMessage {
        source_message_id: None,
        role: "user".to_string(),
        content: "run the plan".to_string(),
        tool_calls: vec![],
        duration_secs: None,
        title: None,
        tool_data: None,
    }];
    app.bump_display_messages_version();
    app.status = ProcessingStatus::Idle;

    for width in [100u16, 60] {
        let backend = ratatui::backend::TestBackend::new(width, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let text = render_and_snap(&app, &mut terminal);
        let band: Vec<&str> = text.lines().take(8).collect();
        let joined = band.join("\n");
        assert!(
            joined.contains("1 1/2") && joined.contains("2 0/1"),
            "phase pips at {width}:\n{text}"
        );
        let alpha = band
            .iter()
            .find(|row| row.contains("stage one alpha"))
            .unwrap();
        assert!(
            alpha.contains("alpha lane 🦨"),
            "lane row at {width}:\n{text}"
        );
        let beta = band
            .iter()
            .find(|row| row.contains("stage one beta"))
            .unwrap();
        assert!(
            beta.contains("beta lane 🦝"),
            "lane row at {width}:\n{text}"
        );
        if width == 100 {
            assert!(alpha.contains("counting to 40"), "live activity:\n{text}");
        }
    }

    // Later live activity cannot replace the recorded snapshot.
    app.remote_swarm_members[0].status = "failed".into();
    assert!(!app.pinned_todos_payload_ref().unwrap().contains("failed"));
}

#[test]
fn debug_inject_todos_preserves_history_without_reopening_a_card() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    let payload = serde_json::json!({"todos":[{"id":"debug", "content":"Authorize", "status":"pending", "priority":"high", "requires_user_auth":{"reason":"Only the owner can approve"}}]});
    let response = app.handle_debug_command(&format!("inject:todos:{payload}"));
    assert!(
        response.starts_with("OK: injected todos message"),
        "{response}"
    );
    let message = app.display_messages.last().unwrap();
    assert_eq!(message.role, "todos");
    assert_eq!(message.title.as_deref(), Some("Todos"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message.content).unwrap(),
        payload
    );
    let backend = ratatui::backend::TestBackend::new(120, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let text = render_and_snap(&app, &mut terminal);
    assert!(
        !text.contains("Authorize") && !text.contains("Needs your login"),
        "{text}"
    );
}

#[test]
fn expanded_pinned_todo_band_scrolls_when_taller_than_budget() {
    let _env_lock = crate::storage::lock_test_env();
    let _render_lock = crate::tui::ui::render_state_test_lock();
    let _pin = PinTodosEnvGuard::enable();
    let mut app = create_test_app();
    app.pinned_todos_expanded = true;
    let todos: Vec<_> = (0..40)
        .map(|i| pinned_band_todo(&format!("t{i}"), &format!("Task number {i}"), "pending"))
        .collect();
    app.is_replay = true;
    app.pinned_todos_payload = Some(serde_json::json!({ "todos": todos }).to_string());
    crate::tui::ui::viewport::reset_pinned_todo_scroll();

    let (lines, _) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, 80, 30);
    assert!(
        lines.len() <= 21,
        "expanded band is bounded: {}",
        lines.len()
    );
    assert!(lines[0].to_string().contains("scroll"));
    crate::tui::ui::viewport::publish_pinned_todo_scroll_for_test();
    assert!(crate::tui::ui::viewport::scroll_pinned_todos(3));
    let (scrolled, _) = crate::tui::ui::viewport::pinned_todo_band_lines(&app, 80, 30);
    assert_ne!(lines[1].to_string(), scrolled[1].to_string());
    crate::tui::ui::viewport::reset_pinned_todo_scroll();
}

#[path = "todo_card_additional_tests.rs"]
mod additional_resumed_local_snapshot_keeps_polling_so_card_does_not_go_stale;
