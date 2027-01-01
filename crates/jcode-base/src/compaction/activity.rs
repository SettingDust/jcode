use crate::bus::{Bus, BusEvent};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

// Match stage.failed's cooldown. Expiry clears the label without scheduling work.
const RETRY_TTL: Duration = Duration::from_secs(60);

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct CompactionActivity {
    pub active: bool,
    pub progress: Option<(usize, usize)>,
    pub failed_timeout: Option<bool>,
}

#[derive(Default)]
struct Session {
    latest: Arc<()>,
    running: usize,
    progress: Option<(usize, usize)>,
    failure: Option<(bool, Instant)>,
}

static RUNNING: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);

pub fn background_compaction_activity(session: &str) -> CompactionActivity {
    let sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = sessions.get(session) else {
        return Default::default();
    };
    CompactionActivity {
        active: state.running > 0,
        progress: state.progress,
        failed_timeout: state
            .failure
            .filter(|(_, until)| state.running == 0 && Instant::now() < *until)
            .map(|(timeout, _)| timeout),
    }
}

pub fn background_compaction_active(session: &str) -> bool {
    background_compaction_activity(session).active
}

fn changed(session: &str) {
    Bus::global().publish(BusEvent::CompactionActivityChanged(session.to_owned()));
}

// Older guards still count as running but cannot overwrite a replacement's status.
pub(super) struct Running {
    session: String,
    token: Arc<()>,
}

impl Running {
    pub(super) fn start(session: &str) -> Self {
        let token = Arc::new(());
        let mut sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let state = sessions.entry(session.to_owned()).or_default();
        state.running += 1;
        state.latest = token.clone();
        state.progress = None;
        state.failure = None;
        drop(sessions);
        changed(session);
        Self {
            session: session.to_owned(),
            token,
        }
    }

    pub(super) fn progress(&self, done: usize, total: usize) {
        let mut sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = sessions.get_mut(&self.session)
            && Arc::ptr_eq(&state.latest, &self.token)
            && state.failure.is_none()
            && total > 0
            && done <= total
            && state
                .progress
                .is_none_or(|(last, count)| count == total && done > last)
        {
            state.progress = Some((done, total));
            drop(sessions);
            changed(&self.session);
        }
    }

    // Only explicit failures survive Drop. Cancellation simply removes progress.
    pub(super) fn failed(&self, timeout: bool) {
        let mut sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = sessions.get_mut(&self.session)
            && Arc::ptr_eq(&state.latest, &self.token)
        {
            state.failure = Some((timeout, Instant::now() + RETRY_TTL));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = sessions.get_mut(&self.session) else {
            return;
        };
        state.running -= 1;
        if Arc::ptr_eq(&state.latest, &self.token) {
            state.progress = None;
        } else if state.running > 0 {
            return;
        }
        if state.running == 0 {
            if let Some((_, until)) = state.failure {
                let session = self.session.clone();
                let token = state.latest.clone();
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move {
                        tokio::time::sleep_until(until.into()).await;
                        expire(&session, &token);
                    });
                }
            } else {
                sessions.remove(&self.session);
            }
        }
        drop(sessions);
        changed(&self.session);
    }
}

fn expire(session: &str, token: &Arc<()>) {
    let mut sessions = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if sessions
        .get(session)
        .is_some_and(|s| s.running == 0 && Arc::ptr_eq(&s.latest, token))
    {
        sessions.remove(session);
        drop(sessions);
        changed(session);
    }
}

#[test]
fn compaction_activity_tracks_overlapping_tasks_by_session() {
    let id = "test-overlapping-compaction";
    let first = Running::start(id);
    let second = Running::start(id);
    assert!(background_compaction_active(id));
    assert!(!background_compaction_active("test-other-compaction"));
    second.progress(1, 3);
    first.progress(2, 4);
    first.failed(true);
    second.progress(0, 3);
    assert_eq!(background_compaction_activity(id).progress, Some((1, 3)));
    drop(first);
    assert!(background_compaction_active(id));
    drop(second);
    assert_eq!(
        background_compaction_activity(id),
        CompactionActivity::default()
    );
}

#[test]
fn retry_expiration_cannot_clear_a_later_failure() {
    let id = "test-compaction-expiry";
    let other = Running::start("test-independent-compaction");
    other.progress(0, 2);
    let first = Running::start(id);
    let old = first.token.clone();
    first.failed(true);
    drop(first);
    assert_eq!(
        background_compaction_activity(id).failed_timeout,
        Some(true)
    );
    let retry = Running::start(id);
    assert_eq!(background_compaction_activity(id).failed_timeout, None);
    let current = retry.token.clone();
    retry.failed(false);
    drop(retry);
    expire(id, &old);
    assert_eq!(
        background_compaction_activity(id).failed_timeout,
        Some(false)
    );
    expire(id, &current);
    assert_eq!(
        background_compaction_activity(id),
        CompactionActivity::default()
    );
    assert_eq!(
        background_compaction_activity(&other.session).progress,
        Some((0, 2))
    );
}
