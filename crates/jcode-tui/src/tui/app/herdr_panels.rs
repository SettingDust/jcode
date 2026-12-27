//! Read-only Herdr Core panel snapshots. The UI never probes the filesystem.
use super::App;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Panels {
    enabled: Arc<AtomicBool>,
    sender: Option<SyncSender<Option<Value>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    checked: Option<Instant>,
    session: String,
    workers: String,
    last_open: u128,
    panel_action: Option<(&'static str, u64)>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Panels {
    pub(super) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub(super) fn visible(&self) -> bool {
        self.enabled() && !self.workers.is_empty()
    }

    pub(super) fn open(&mut self) -> bool {
        if !self.enabled() {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        self.last_open = now.as_nanos().max(self.last_open + 1);
        self.workers = self.last_open.to_string();
        true
    }

    pub(super) fn close(&mut self) -> bool {
        !std::mem::take(&mut self.workers).is_empty()
    }

    pub(super) fn request(&mut self, action: &'static str) -> bool {
        if !self.enabled() {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        self.panel_action = Some((action, now.as_millis() as u64));
        self.checked = None;
        true
    }

    fn start(&mut self) {
        let Ok(id) = jcode_env::var("HC_TERMINAL_ID") else {
            return;
        };
        if !safe_id(&id) {
            return;
        }
        let (tx, rx) = sync_channel::<Option<Value>>(1);
        let enabled = self.enabled.clone();
        let thread = std::thread::Builder::new()
            .name("herdr-panels".into())
            .spawn(move || {
                let Ok(home) = crate::storage::jcode_dir() else {
                    return;
                };
                let directory = home.join("herdr-panels");
                let marker = directory.join("enabled");
                let path = directory.join(format!("{id}.json"));
                let mut previous = Vec::new();
                for snapshot in rx {
                    let active = marker.is_file();
                    enabled.store(active, Ordering::Relaxed);
                    if !active {
                        cleanup(&path, &mut previous);
                    } else if let Some(value) = snapshot {
                        let _ = publish(&path, &mut previous, &value);
                    }
                }
                cleanup(&path, &mut previous);
            });
        if let Ok(thread) = thread {
            self.sender = Some(tx);
            self.thread = Some(thread);
        }
    }

    pub(super) fn sync(&mut self, app: &App, session: &str, title: &str) {
        if self
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        if self.checked.is_none() && self.sender.is_none() {
            self.start();
        }
        self.checked = Some(Instant::now());
        if self.session != session || !self.enabled() {
            self.close();
            self.panel_action = None;
            self.session = session.to_owned();
        }
        if let Some(tx) = &self.sender {
            let snapshot = self.enabled().then(|| {
                let mut data = snapshot(app, title, &self.workers);
                data["panel"] = json!(self.panel_action);
                data
            });
            let _ = tx.try_send(snapshot);
        }
    }
}

impl Drop for Panels {
    fn drop(&mut self) {
        self.sender.take();
        // Only wait at teardown, so the process cannot exit before cleanup.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn snapshot(app: &App, title: &str, workers: &str) -> Value {
    // Without a server payload current_todo_state may fall back to disk.
    let tasks: Vec<_> = if app.remote_todos_payload.is_some() {
        app.current_todo_state()
            .0
            .iter()
            .map(|todo| {
                json!({
                    "content": todo.content, "status": todo.status, "group": todo.group,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "title": title,
        "model": app.remote_provider_model.as_deref().unwrap_or_default(),
        "effort": app.remote_reasoning_effort.as_deref().unwrap_or_default(),
        "used": app.current_stream_context_tokens(),
        "limit": app.context_limit,
        "compacting": app.remote_compacting,
        "tasks": tasks,
        "agents": app.worker_groups(),
        "workers": workers,
    })
}

fn publish(path: &Path, previous: &mut Vec<u8>, value: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if *previous == bytes {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(&bytes)?;
    file.persist(path)?;
    *previous = bytes;
    Ok(())
}

fn cleanup(path: &Path, previous: &mut Vec<u8>) {
    if !previous.is_empty() {
        let _ = std::fs::remove_file(path);
        previous.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::todos_view::handle_todos_view_command;
    use super::*;

    #[test]
    fn panel_ids_and_atomic_updates() {
        assert!(safe_id("hc-1_2"));
        for invalid in ["", "../bad", "a/b", "a\\b", "C:bad"] {
            assert!(!safe_id(invalid));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hc-1_2.json");
        let mut previous = Vec::new();
        publish(&path, &mut previous, &json!(1)).unwrap();
        let original = dir.path().join("original");
        std::fs::hard_link(&path, &original).unwrap();
        publish(&path, &mut previous, &json!(1)).unwrap();
        std::fs::write(&original, "check").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "check");
        publish(&path, &mut previous, &json!(2)).unwrap();
        assert_eq!(std::fs::read_to_string(&original).unwrap(), "check");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
        cleanup(&path, &mut previous);
        assert!(!path.exists());
    }

    #[test]
    fn floating_workers_reopen_without_a_sidebar() {
        let mut app = App::new_for_remote(None);
        let empty = snapshot(&app, "test", "");
        assert_eq!(empty["tasks"], json!([]));
        assert_eq!(empty["agents"], json!([]));
        assert_eq!(empty["workers"], "");
        app.herdr_panels
            .get_mut()
            .enabled
            .store(true, Ordering::Relaxed);
        assert!(handle_todos_view_command(&mut app, "/workers"));
        let first = app.herdr_panels.borrow().workers.clone();
        assert!(!first.is_empty());
        assert!(handle_todos_view_command(&mut app, "/workers on"));
        assert_ne!(app.herdr_panels.borrow().workers, first);
        assert!(app.workers.page.is_none());
        assert!(handle_todos_view_command(&mut app, "/workers off"));
        assert!(app.herdr_panels.borrow().workers.is_empty());
        app.toggle_timeline();
        assert!(!app.timeline_visible());
        assert_eq!(
            app.herdr_panels.borrow().panel_action.unwrap().0,
            "timeline"
        );
        app.toggle_side_panel();
        assert_eq!(app.herdr_panels.borrow().panel_action.unwrap().0, "panel");
    }
}
