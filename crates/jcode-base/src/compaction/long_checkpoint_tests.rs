#[tokio::test(start_paused = true)]
async fn slow_automatic_batches_advance_through_long_history_without_replay() {
    use tokio::time::{Duration, Instant, sleep};

    let (mut manager, mut history, model) = checkpoint_fixture(10);
    model.set_model("slow_batch").unwrap();
    manager.compaction_config.summary_timeout_secs = 120;
    manager.set_budget(272_000);
    assert!(manager.compaction_config.adaptive.cache_aware);
    manager.compaction_config.chunk_tokens = 24_000;

    // Ten distinct turns of roughly 24.1k tokens each, followed by two protected turns.
    let payload = "x".repeat(24_100 * CHARS_PER_TOKEN);
    for i in 0..10 {
        history[2 * i] = Message::user(&format!("block {i} {payload}"));
    }

    for (new_blocks, total_blocks) in [(4, 4), (4, 8), (2, 10)] {
        manager.schedule.pass = scheduler::Pass::Force;
        let started = Instant::now();
        manager
            .start_adaptive(&history, model.clone(), false, None)
            .unwrap();

        // Sleeping lets Tokio run the worker and advance to each successive timer.
        // Bound polling so a stuck worker fails instead of spinning on paused time.
        for _ in 0..180 {
            if manager.pending_task.is_none() {
                break;
            }
            sleep(Duration::from_secs(1)).await;
            manager.check_and_apply_compaction_with(&history);
        }
        assert!(manager.pending_task.is_none());
        assert!(started.elapsed() >= Duration::from_secs(40 * new_blocks));
        assert_eq!(model.2.load(Ordering::SeqCst), total_blocks);
        assert_eq!(manager.compacted_count, 2 * total_blocks);
        assert!(std::ptr::eq(
            manager.active_messages(&history),
            &history[2 * total_blocks..]
        ));
    }
}
