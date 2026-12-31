use super::{create_test_app, handle_server_event, process_remote_followups, startup_history};
use crate::protocol::{Request, ServerEvent};
use crate::tui::app::remote::handle_tick;
use crate::tui::backend::RemoteConnection;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};

#[test]
fn initial_todo_poll_is_satisfied_only_by_a_push_for_this_attach() {
    for pushes in [true, false] {
        let mut app = create_test_app();
        app.is_remote = true;
        app.resume_session_id = Some("resume".into());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let mut remote = RemoteConnection::dummy();
        let snapshot = |session: &str, pushes| ServerEvent::Todos {
            session_id: session.into(),
            payload: r#"{"todos":[],"plan":{},"goals":[]}"#.into(),
            pushes,
        };
        handle_server_event(&mut app, snapshot("stale", true), &mut remote);
        assert!(!app.remote_todos_pushed);
        assert!(app.remote_todos_requested_at.is_none());
        handle_server_event(&mut app, snapshot("resume", pushes), &mut remote);
        // The same snapshot can be present locally across a reconnect.
        app.request_remote_todos_refresh_soon();
        assert!(!handle_server_event(
            &mut app,
            snapshot("resume", pushes),
            &mut remote
        ));
        handle_server_event(&mut app, startup_history("resume"), &mut remote);
        app.set_todos_view_enabled(true, true);
        assert_eq!(app.remote_todos_refresh_due(), !pushes);
        app.request_remote_todos_refresh_soon();
        assert!(
            app.remote_todos_refresh_due(),
            "explicit refresh must still work"
        );
    }
}

#[test]
fn explicit_replay_is_not_duplicated_by_a_due_watchdog() {
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("resume".into());
    app.remote_history_wait_started = Some(Instant::now() - Duration::from_secs(60));
    app.idle_hibernation.history_reload_needed = true;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut remote = RemoteConnection::dummy();
        let (reader, _writer) = remote.take_dummy_peer().unwrap().into_split();
        let mut requests = BufReader::new(reader).lines();
        handle_tick(&mut app, &mut remote).await;
        handle_tick(&mut app, &mut remote).await;
        let request = tokio::time::timeout(Duration::from_secs(2), requests.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(
            serde_json::from_str::<Request>(&request).unwrap(),
            Request::GetHistory { .. }
        ));
        assert_eq!(app.remote_history_recovery_attempts, 0);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), requests.next_line())
                .await
                .is_err()
        );
    });
}

#[test]
fn transcript_wake_accepts_full_replay_for_an_already_loaded_session() {
    let mut app = create_test_app();
    app.is_remote = true;
    app.remote_session_id = Some("sleeping".into());
    app.idle_hibernation.history_reload_needed = true;
    app.model_catalog_after_history = true;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut remote = RemoteConnection::dummy();
        remote.mark_history_loaded();
        handle_tick(&mut app, &mut remote).await;
        assert!(!remote.has_loaded_history());
        assert!(
            app.model_catalog_after_history,
            "catalog must wait for replay"
        );
        let replay = serde_json::from_value(serde_json::json!({
            "type": "history", "id": 1, "session_id": "sleeping",
            "messages": [{"role":"user", "content":"restored"}], "mcp_servers": [], "skills": []
        }))
        .unwrap();
        handle_server_event(&mut app, replay, &mut remote);
        assert!(remote.has_loaded_history());
        assert!(app.remote_history_wait_started.is_none());
        assert!(
            app.display_messages()
                .iter()
                .any(|m| m.content == "restored")
        );
    });
}

#[test]
fn repeated_update_hints_cannot_strand_a_prompt_before_history() {
    let _env = crate::storage::lock_test_env();
    let _mismatch = jcode_env::EnvVarGuard::remove("JCODE_ALLOW_SERVER_VERSION_MISMATCH");
    for automatic in [true, false] {
        let mut app = create_test_app();
        app.is_remote = true;
        app.runtime_mode = crate::tui::app::AppRuntimeMode::RemoteClient;
        app.auto_server_reload = automatic;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let mut remote = RemoteConnection::dummy();
        let mut history = startup_history("session_held_prompt");
        if let ServerEvent::History {
            server_has_update,
            provider_name,
            ..
        } = &mut history
        {
            *server_has_update = Some(true);
            *provider_name = Some("serverless".into());
        }
        rt.block_on(super::super::submit_prepared_remote_input(
            &mut app,
            &mut remote,
            crate::tui::app::input::PreparedInput {
                raw_input: "continue safely".into(),
                expanded: "continue safely".into(),
                images: vec![],
            },
        ))
        .unwrap();
        let expected = if automatic { 3 } else { 0 };
        for _ in 0..expected {
            handle_server_event(&mut app, history.clone(), &mut remote);
            rt.block_on(process_remote_followups(&mut app, &mut remote));
            assert!(!remote.has_loaded_history());
            assert!(app.pending_prompt_before_history.is_some());
        }
        handle_server_event(&mut app, history, &mut remote);
        assert!(remote.has_loaded_history());
        assert_eq!(remote.session_id(), Some("session_held_prompt"));
        // No further server event is guaranteed after a notice-only reload.
        rt.block_on(process_remote_followups(&mut app, &mut remote));
        assert_eq!(app.server_auto_reload_attempts, expected);
        assert!(app.pending_prompt_before_history.is_none());
        assert!(app.is_processing);
        assert_eq!(
            app.display_messages()
                .iter()
                .filter(|m| m.role == "user" && m.content == "continue safely")
                .count(),
            1
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn hosted_reload_waits_out_only_its_own_starting_marker() {
    use crate::server::{ReloadPhase, ReloadState};

    let _env = crate::storage::lock_test_env();
    let temp = tempfile::tempdir().unwrap();
    let _runtime = jcode_env::EnvVarGuard::set("JCODE_RUNTIME_DIR", temp.path());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let this = std::process::id();
    for (pid, phase, age, hold) in [
        (this, ReloadPhase::Starting, 0, true),
        (this + 1, ReloadPhase::Starting, 0, false),
        (this, ReloadPhase::SocketReady, 0, false),
        (this, ReloadPhase::Starting, 45, false),
    ] {
        let marker = ReloadState {
            request_id: "pending-upgrade".into(),
            hash: "old".into(),
            pid,
            phase,
            timestamp: String::new(),
            detail: None,
        };
        let path = crate::server::reload_marker_path();
        assert!(path.starts_with(temp.path()));
        let file = std::fs::File::create(&path).unwrap();
        serde_json::to_writer(&file, &marker).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
            .unwrap();

        let mut app = create_test_app();
        app.is_remote = true;
        app.auto_server_reload = true;
        app.server_auto_reload_attempts = 3;
        app.hidden_queued_system_messages.push("resume work".into());
        let mut remote = RemoteConnection::dummy();
        let mut history = startup_history("session_legacy_daemon");
        if let ServerEvent::History {
            server_has_update,
            provider_name,
            ..
        } = &mut history
        {
            *server_has_update = Some(true);
            *provider_name = Some("serverless".into());
        }
        handle_server_event(&mut app, history, &mut remote);
        assert!(remote.has_loaded_history());
        for _ in 0..2 {
            rt.block_on(process_remote_followups(&mut app, &mut remote));
        }
        if hold {
            rt.block_on(handle_tick(&mut app, &mut remote));
            assert!(
                app.current_message_id.is_none(),
                "legacy server rejects this send"
            );
            assert_eq!(app.hidden_queued_system_messages, ["resume work"]);
            let delay = app
                .remote_queue_retry_not_before
                .unwrap()
                .saturating_duration_since(Instant::now());
            assert!(!delay.is_zero() && delay <= Duration::from_secs(31));
            app.remote_queue_retry_not_before = Some(Instant::now());
        }
        rt.block_on(handle_tick(&mut app, &mut remote));
        let delivered = app
            .current_message_id
            .expect("recovery must eventually send");
        rt.block_on(process_remote_followups(&mut app, &mut remote));
        assert_eq!(app.current_message_id, Some(delivered));
        assert!(app.hidden_queued_system_messages.is_empty());
        assert_eq!(
            app.rate_limit_pending_message
                .as_ref()
                .unwrap()
                .system_reminder
                .as_deref(),
            Some("resume work")
        );
        assert!(path.exists(), "never consume a daemon's marker");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn hosted_reload_rearms_held_input_on_quiet_socket_without_clobbering_draft() {
    let _env = crate::storage::lock_test_env();
    let temp = tempfile::tempdir().unwrap();
    let _runtime = jcode_env::EnvVarGuard::set("JCODE_RUNTIME_DIR", temp.path());
    assert!(crate::server::reload_marker_path().starts_with(temp.path()));
    crate::server::write_reload_state("pending", "old", crate::server::ReloadPhase::Starting, None);
    let mut app = create_test_app();
    app.is_remote = true;
    app.auto_server_reload = true;
    app.server_auto_reload_attempts = 3;
    app.remote_server_has_update = Some(true);
    app.remote_provider_name = Some("serverless".into());
    app.remote_session_id = Some("session_held_prompt".into());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let mut remote = RemoteConnection::dummy();
    remote.mark_history_loaded();
    for prompt in ["held", "new draft"] {
        rt.block_on(super::super::submit_prepared_remote_input(
            &mut app,
            &mut remote,
            crate::tui::app::input::PreparedInput {
                raw_input: prompt.into(),
                expanded: prompt.into(),
                images: vec![],
            },
        ))
        .unwrap();
    }
    rt.block_on(handle_tick(&mut app, &mut remote));
    assert!(!app.is_processing);
    assert_eq!(app.input, "new draft");
    assert_eq!(
        app.pending_prompt_before_history.as_ref().unwrap().expanded,
        "held"
    );
    // Catalog hydration also sends History. Its update hint is deferred
    // behind the same deadline as the user's prompt.
    let mut catalog = startup_history("session_held_prompt");
    if let ServerEvent::History {
        server_has_update,
        provider_name,
        ..
    } = &mut catalog
    {
        *server_has_update = Some(true);
        *provider_name = Some("serverless".into());
    }
    handle_server_event(&mut app, catalog, &mut remote);
    rt.block_on(process_remote_followups(&mut app, &mut remote));
    assert!(app.pending_server_reload);
    assert!(!app.is_processing);
    crate::server::clear_reload_marker();
    app.remote_queue_retry_not_before = Some(Instant::now());
    rt.block_on(handle_tick(&mut app, &mut remote));
    assert!(std::mem::take(&mut app.pending_queued_dispatch));
    rt.block_on(process_remote_followups(&mut app, &mut remote));
    assert_eq!(
        app.rate_limit_pending_message.as_ref().unwrap().content,
        "held"
    );
    assert!(app.pending_prompt_before_history.is_none());
    assert_eq!(app.input, "new draft");
}

#[test]
fn consecutive_enter_during_setup_preserves_first_send_and_second_draft() {
    use super::super::apply_terminal_event;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    for wait in ["history", "model", "catalog", "rejected"] {
        let mut app = create_test_app();
        app.is_remote = true;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut remote = RemoteConnection::dummy();
            if wait != "history" {
                remote.mark_history_loaded();
            }
            app.remote_model_switch_in_flight = matches!(wait, "model" | "rejected");
            app.auth_catalog_refresh_pending = wait == "catalog";
            let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
            for text in ["first", "second"] {
                app.input = format!("{text} {}", crate::tui::attachment::marker("image/png", 1));
                app.cursor_pos = app.input.len();
                app.pending_images.push(("image/png".into(), text.into()));
                let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                apply_terminal_event(&mut app, &mut terminal, &mut remote, Some(Ok(enter)))
                    .await
                    .unwrap();
                if text == "first" {
                    assert!(app.input.is_empty(), "{wait}");
                }
            }
            let held = app
                .pending_prompt_before_history
                .as_ref()
                .or(app.pending_prompt_after_model_switch.as_ref())
                .unwrap();
            assert!(
                held.expanded.starts_with("first"),
                "{wait}: {}",
                held.expanded
            );
            assert_eq!(held.images[0].1, "first");
            assert!(app.input.starts_with("second"));
            assert_eq!(app.pending_images[0].1, "second");
            if wait == "rejected" {
                handle_server_event(
                    &mut app,
                    ServerEvent::ModelChanged {
                        context_window: None,
                        id: 0,
                        model: "test".into(),
                        provider_name: None,
                        error: Some("switch failed".into()),
                        provider_oauth_email: None,
                        provider_oauth_account_label: None,
                        resolved_credential: None,
                        reasoning_effort: None,
                    },
                    &mut remote,
                );
                assert!(app.input.starts_with("second [image 1]"));
                assert_eq!(app.pending_images[0].1, "second");
                assert_eq!(app.pending_images[1].1, "first");
                assert!(app.pending_prompt_after_model_switch.is_none());
                assert!(app.current_message_id.is_none());
                return;
            }
            remote.mark_history_loaded();
            app.remote_model_switch_in_flight = false;
            app.auth_catalog_refresh_pending = false;
            process_remote_followups(&mut app, &mut remote).await;
            process_remote_followups(&mut app, &mut remote).await;
            assert_eq!(
                app.display_messages()
                    .iter()
                    .filter(|m| m.role == "user")
                    .count(),
                1
            );
            let sent = app.rate_limit_pending_message.as_ref().unwrap();
            assert!(sent.content.starts_with("first"));
            assert_eq!(sent.images[0].1, "first");
            assert!(app.input.starts_with("second"));
            assert_eq!(app.pending_images[0].1, "second");
            assert!(app.queued_messages().is_empty());
        });
    }
}
