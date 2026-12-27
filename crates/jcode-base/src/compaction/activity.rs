use crate::bus::{Bus, BusEvent};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

static RUNNING: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);

pub fn background_compaction_active(session: &str) -> bool {
    RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(session)
}

// A replacement task can start before cancellation drops the previous future.
pub(super) struct Running(String);

impl Running {
    pub(super) fn start(session: &str) -> Self {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let count = running.entry(session.to_owned()).or_default();
        *count += 1;
        if *count == 1 {
            drop(running);
            Bus::global().publish(BusEvent::CompactionActivityChanged(session.to_owned()));
        }
        Self(session.to_owned())
    }
}

#[test]
fn compaction_activity_tracks_overlapping_tasks_by_session() {
    let id = "test-overlapping-compaction";
    let first = Running::start(id);
    let second = Running::start(id);
    assert!(background_compaction_active(id));
    assert!(!background_compaction_active("test-other-compaction"));
    drop(first);
    assert!(background_compaction_active(id));
    drop(second);
    assert!(!background_compaction_active(id));
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = running.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                running.remove(&self.0);
                drop(running);
                Bus::global().publish(BusEvent::CompactionActivityChanged(self.0.clone()));
            }
        }
    }
}
