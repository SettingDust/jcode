use super::*;

fn assert_dm_rebuild_matches_full(
    before: Vec<DisplayMessage>,
    after: Vec<DisplayMessage>,
    width: u16,
) -> Arc<PreparedMessages> {
    let state = TestState {
        display_messages: before,
        ..Default::default()
    };
    let base = Arc::new(prepare::prepare_body(&state, width, false));
    let previous_count = state.display_messages.len();
    let state = TestState {
        display_messages: after,
        messages_version: 1,
        ..Default::default()
    };
    let (incremental, path) = prepare::build_body_from_base(
        &state,
        width,
        base,
        previous_count,
        0,
        state.display_messages.len(),
    );
    assert_ne!(path, "full", "test must exercise cache reuse");
    let full = prepare::prepare_body(&state, width, false);
    assert_eq!(incremental.wrapped_lines, full.wrapped_lines);
    assert_eq!(incremental.raw_plain_lines, full.raw_plain_lines);
    assert_eq!(incremental.wrapped_copy_offsets, full.wrapped_copy_offsets);
    assert_eq!(incremental.user_prompt_texts, full.user_prompt_texts);
    assert_eq!(incremental.wrapped_user_indices, full.wrapped_user_indices);
    assert_eq!(
        incremental.wrapped_user_prompt_starts,
        full.wrapped_user_prompt_starts
    );
    assert_eq!(
        incremental.wrapped_user_prompt_ends,
        full.wrapped_user_prompt_ends
    );
    let boundaries = |body: &PreparedMessages| {
        body.message_boundaries
            .iter()
            .map(|b| (b.msg_hash, b.wrapped_len, b.raw_len, b.user_prompt_len))
            .collect::<Vec<_>>()
    };
    assert_eq!(boundaries(&incremental), boundaries(&full));
    let raw_map = |body: &PreparedMessages| {
        body.wrapped_line_map
            .iter()
            .map(|m| m.raw_line)
            .collect::<Vec<_>>()
    };
    assert_eq!(raw_map(&incremental), raw_map(&full));
    incremental
}

fn dm(sender: &str, body: &str) -> DisplayMessage {
    DisplayMessage::swarm(format!("DM from {sender}"), body)
}

#[test]
fn hosted_swarm_waits_never_number_prompts_or_expose_wait_ids() {
    let _guard = viewport_snapshot_test_lock();
    let id = "1b182cd1-cb68-4341-9b3f-7ec3744add06";
    let before = vec![DisplayMessage::assistant("Worker report")];
    let mut after = before.clone();
    after.push(DisplayMessage::user(format!("Swarm wait {id} satisfied")));
    after.push(DisplayMessage::system(format!("Swarm wait {id} timed out")));
    after.push(DisplayMessage::background_task(format!(
        "Swarm wait {id} interrupted by gateway restart. Check worker status."
    )));
    after.push(DisplayMessage::user("next prompt"));
    for width in [24, 100] {
        let body = assert_dm_rebuild_matches_full(before.clone(), after.clone(), width);
        assert_eq!(body.user_prompt_texts.len(), 1);
        assert_eq!(body.user_prompt_texts[0].as_ref(), "next prompt");
        assert_eq!(
            body.message_boundaries[0].wrapped_len,
            body.message_boundaries[1].wrapped_len
        );
        let screen = wrapped_row_texts(&body).join("\n");
        assert_eq!(screen.matches("╭─  User ─").count(), 1, "{screen}");
        assert!(screen.contains("│ next prompt"), "{screen}");
        assert!(
            !screen.contains("1b182cd1") && !screen.contains("satisfied"),
            "{screen}"
        );
        assert_eq!(screen.matches("🐝 Swarm await").count(), 2, "{screen}");
        assert!(
            body.wrapped_lines
                .iter()
                .all(|line| line.width() <= usize::from(width))
        );
        if width == 100 {
            assert!(screen.contains("🐝 Swarm await · timed out"), "{screen}");
            assert!(
                screen.contains("interrupted by gateway restart. Check worker status."),
                "{screen}"
            );
        }
    }
}

#[test]
fn compact_dm_routine_await_is_hidden_but_failures_stay_visible() {
    let _guard = viewport_snapshot_test_lock();
    let before = vec![DisplayMessage::user("Wait for workers")];
    let mut after = before.clone();
    after.push(DisplayMessage::background_task(
        "🐝 **Swarm await started** · watching `fox`\n\nWaiting in the background.",
    ));
    let hidden = assert_dm_rebuild_matches_full(before, after.clone(), 100);
    assert_eq!(hidden.message_boundaries.len(), 2);
    assert_eq!(
        hidden.message_boundaries[0].wrapped_len,
        hidden.message_boundaries[1].wrapped_len
    );
    assert!(
        !wrapped_row_texts(&hidden)
            .join("\n")
            .contains("Swarm await started")
    );
    let before = after.clone();
    after.push(DisplayMessage::background_task(
        "🐝 **Swarm await finished**\n\nAll members done.\n\nMember statuses:\n  ✓ fox (completed)",
    ));
    after.push(DisplayMessage::swarm(
        "🐝 Swarm await",
        "1/2 matched · 1 ready, 1 running",
    ));
    let finished = assert_dm_rebuild_matches_full(before, after.clone(), 100);
    let text = wrapped_row_texts(&finished).join("\n");
    assert!(!text.contains("Swarm await"), "{text}");
    let before = after.clone();
    after.push(DisplayMessage::swarm(
        "🐝 Swarm await",
        "1/1 matched · 1 failed",
    ));
    let failed = assert_dm_rebuild_matches_full(before, after, 100);
    let text = wrapped_row_texts(&failed).join("\n");
    assert!(text.contains("failed"), "{text}");
}

#[test]
fn consecutive_dms_keep_each_body_on_append_and_edit() {
    let _guard = viewport_snapshot_test_lock();
    let before = vec![DisplayMessage::user("review"), dm("fox", "first note")];
    let mut after = before.clone();
    after.push(dm("cow", "second note"));
    let body = assert_dm_rebuild_matches_full(before, after.clone(), 100);
    let text = wrapped_row_texts(&body).join("\n");
    assert!(
        text.contains("first note") && text.contains("second note"),
        "{text}"
    );
    assert!(text.contains("╭─  DM · 🦊 fox"), "{text}");
    assert_eq!(text.matches("╭─  DM ·").count(), 2, "{text}");
    assert!(!text.contains(" Agent"), "{text}");
    let before = after.clone();
    after[2] = dm("cow", "updated note");
    after.push(DisplayMessage::swarm("Task · sheep", "Check results"));
    let narrow = assert_dm_rebuild_matches_full(before.clone(), after.clone(), 24);
    let screen = wrapped_row_texts(&narrow).join("\n");
    assert_eq!(screen.matches("╭─  DM").count(), 2, "{screen}");
    assert_eq!(screen.matches(" Agent").count(), 1, "{screen}");
    assert!(narrow.wrapped_lines.iter().all(|line| line.width() <= 24));
    let body = assert_dm_rebuild_matches_full(before, after, 100);
    let text = wrapped_row_texts(&body).join("\n");
    assert!(
        text.contains("updated note") && !text.contains("second note"),
        "{text}"
    );
}
