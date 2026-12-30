use super::{App, Path, SyncSender, Value, json, publish, safe_id};
use std::path::PathBuf;

use super::{Arc, AtomicBool, Duration, Instant, Ordering, SystemTime, UNIX_EPOCH};

pub(super) struct Watch {
    path: PathBuf,
    watching: Arc<AtomicBool>,
    session: String,
    expires: u64,
}
impl Watch {
    pub(super) fn new(path: PathBuf, watching: Arc<AtomicBool>) -> Self {
        Self {
            path,
            watching,
            session: String::new(),
            expires: 0,
        }
    }
    pub(super) fn clear(&mut self) {
        self.expires = 0;
        self.watching.store(false, Ordering::Relaxed);
    }
    pub(super) fn sync(&mut self, data: &mut Value) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let session = data["context"]["session"].as_str().unwrap_or_default();
        if self.session != session {
            self.clear();
            self.session = session.to_owned();
        }
        // Consume the create-only heartbeat independently of user commands.
        if let Ok(raw) = std::fs::read(&self.path)
            && std::fs::remove_file(&self.path).is_ok()
            && let Ok(v) = serde_json::from_slice::<Value>(&raw)
            && v["session"] == session
            && !session.is_empty()
            && let Some(at) = v["at"].as_u64()
            && at <= now
        {
            self.expires = at + 7000;
        }
        self.watching.store(now < self.expires, Ordering::Relaxed);
        data["treeWatch"] = json!(true);
        if now >= self.expires {
            if let Some(obj) = data.as_object_mut() {
                obj.remove("treeLive");
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Live {
    pub(super) watching: Arc<AtomicBool>,
    dirty: bool,
    requested: Option<Instant>,
    version: Option<u64>,
    preview: Option<Value>,
}
impl Live {
    pub(super) fn reset(&mut self) {
        self.watching.store(false, Ordering::Relaxed);
        self.version = None;
        self.preview = None;
        self.requested = None;
        self.dirty = false;
    }
    pub(super) fn capture(&mut self, app: &App, session: &str, data: &mut Value) {
        if !self.watching.load(Ordering::Relaxed) {
            if self.version.is_some() {
                self.reset();
            }
            return;
        }
        let old = self.version.replace(app.display_messages_version);
        self.dirty |= app.is_processing || old != self.version;
        if app.is_processing {
            self.preview = Some(preview(app, session));
        }
        if let Some(p) = &self.preview {
            data["treeLive"] = p.clone();
        }
    }
}

// Only provisional rows come from the renderer. Never send tool arguments,
// internal messages, or a synthetic id to a transcript mutation.
fn preview(app: &App, session: &str) -> Value {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut entries = Vec::new();
    let mut add = |id: String, role: &str, content: &str, intent: Option<&str>| {
        let raw: String = content.trim_start().chars().take(180).collect();
        let text = crate::message::redact_secrets(&raw);
        let intent = intent.map(|s| {
            crate::message::redact_secrets(&s.chars().take(180).collect::<String>()).to_string()
        });
        entries.push(json!({"id":id,"role":role,"text":text,"intent":intent,"current":false}));
    };
    let rows = &app.display_messages;
    let start = rows.len().saturating_sub(128);
    if let Some(i) = rows[start..]
        .iter()
        .rposition(|m| m.role == "user")
        .map(|i| start + i)
        .or_else(|| (start > 0).then_some(start))
    {
        for (index, m) in rows.iter().enumerate().skip(i) {
            match m.role.as_str() {
                "user" | "assistant" if !m.content.is_empty() => {
                    add(format!("live-{index}"), &m.role, &m.content, None)
                }
                "tool" => {
                    if let Some(tool) = &m.tool_data {
                        add(
                            format!("live-tool-{}", tool.id),
                            &tool.name,
                            &m.content,
                            tool.intent.as_deref(),
                        )
                    }
                }
                _ => {}
            }
        }
    }
    for tool in app.streaming_tool_calls.iter().rev().take(128).rev() {
        add(
            format!("live-tool-{}", tool.id),
            &tool.name,
            tool.intent.as_deref().unwrap_or("执行中…"),
            None,
        );
    }
    if !app.streaming.streaming_text.is_empty() {
        add(
            format!("live-{}", rows.len()),
            "assistant",
            &app.streaming.streaming_text,
            None,
        );
    }
    entries.drain(..entries.len().saturating_sub(128));
    if let Some(last) = entries.last_mut() {
        last["current"] = json!(true);
    }
    let mut hash = DefaultHasher::new();
    entries.hash(&mut hash);
    let base = app
        .tree_snapshot
        .as_deref()
        .filter(|v| v["session"] == session)
        .and_then(|v| v["revision"].as_str())
        .unwrap_or_default();
    json!({"session":session,"baseRevision":base,"revision":format!("live-{:016x}",hash.finish()),"entries":entries})
}

impl App {
    pub(crate) fn poll_herdr_tree(&mut self) {
        let panels = self.herdr_panels.get_mut();
        if let Some(rx) = &panels.tree_commands
            && let Ok(action) = rx.try_recv()
        {
            if action["session"]
                .as_str()
                .is_some_and(|id| Some(id) == self.active_client_session_id())
                && !(self.is_processing && action["op"] == "list")
            {
                self.send_tree_command(action);
            }
            return;
        }
        let live = &mut panels.live;
        if live.version.is_none()
            || !live.watching.load(Ordering::Relaxed)
            || self.is_processing
            || self.tree.pending.is_some()
            || self.tree.queued.is_some()
        {
            return;
        }
        if live.requested.is_some()
            && !live.dirty
            && self
                .tree_snapshot
                .as_ref()
                .is_some_and(|t| t["session"] == panels.session && t["error"].is_null())
        {
            live.preview = None;
            live.requested = None;
        }
        if live.dirty
            || live
                .requested
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(3))
        {
            live.dirty = false;
            live.requested = Some(Instant::now());
            if self.herdr_panels.borrow().session.as_str()
                == self.active_client_session_id().unwrap_or_default()
            {
                self.send_tree_command(json!({"op":"list"}));
            }
        }
    }
}

pub(super) struct Bridge {
    command: PathBuf,
    tx: SyncSender<Value>,
    parts: Vec<PathBuf>,
    revision: String,
}

impl Bridge {
    pub(super) fn new(dir: &Path, id: &str, tx: SyncSender<Value>) -> Self {
        let command = dir.join(format!("{id}.tree-command.json"));
        // Terminal addresses are reused after a restart.
        let _ = std::fs::remove_file(&command);
        Self {
            command,
            tx,
            parts: Vec::new(),
            revision: String::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        for part in self.parts.drain(..) {
            let _ = std::fs::remove_file(part);
        }
        self.revision.clear();
    }

    pub(super) fn sync(&mut self, data: &mut Value, snapshot: Option<&Value>) {
        if let Ok(raw) = std::fs::read(&self.command)
            && std::fs::remove_file(&self.command).is_ok()
            && let Ok(action) = serde_json::from_slice::<Value>(&raw)
            && action["session"] == data["context"]["session"]
        {
            let _ = self.tx.try_send(action);
        }
        let tree = snapshot.unwrap_or(&Value::Null);
        let Some(revision) = tree["revision"].as_str().filter(|s| safe_id(s)) else {
            self.clear();
            return;
        };
        if revision != self.revision {
            self.clear();
            let Ok(raw) = serde_json::to_string(tree) else {
                return;
            };
            // The desktop SDK caps each read at 1 MiB. Allow for JSON escaping.
            let mut rest = raw.as_str();
            if rest.len() > 384 * 1024 {
                while !rest.is_empty() {
                    let end = rest.floor_char_boundary(384 * 1024);
                    let (chunk, tail) = rest.split_at(end);
                    let path = self
                        .command
                        .with_extension("")
                        .with_extension(format!("tree-{revision}-{}.json", self.parts.len()));
                    if publish(&path, &mut Vec::new(), &json!(chunk)).is_err() {
                        self.clear();
                        data["tree"] = json!({"error":"无法写入会话树"});
                        return;
                    }
                    self.parts.push(path);
                    rest = tail;
                }
            }
            self.revision = revision.to_owned();
        }
        if self.parts.is_empty() {
            data["tree"] = tree.clone();
        } else {
            data["tree"] = json!({"session":tree["session"],"revision":revision,"parts":self.parts.len(),"error":tree["error"]});
        }
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn herdr_tree_watch_expires_and_cannot_cross_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let active = Arc::new(AtomicBool::new(false));
        let mut watch = Watch::new(dir.path().join("watch"), active.clone());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let mut data = json!({"context":{"session":"s"}});
        for (session, at, expected) in [
            ("other", now, false),
            ("s", now - 8000, false),
            ("s", now, true),
        ] {
            std::fs::write(&watch.path, json!({"session":session,"at":at}).to_string()).unwrap();
            watch.sync(&mut data);
            assert_eq!(active.load(Ordering::Relaxed), expected);
            assert!(!watch.path.exists());
        }
        watch.sync(&mut data);
        assert!(active.load(Ordering::Relaxed));
        data["context"]["session"] = json!("other");
        data["treeLive"] = json!({"session":"s"});
        watch.sync(&mut data);
        assert!(data["treeLive"].is_null());
        assert!(!active.load(Ordering::Relaxed));
    }

    #[test]
    fn herdr_tree_live_is_bounded_and_reconciles_after_reply() {
        let mut app = crate::tui::app::tests::create_test_app();
        let id = app.session.id.clone();
        app.is_processing = true;
        app.tree_snapshot = Some(Arc::new(json!({"session":id,"revision":"base"})));
        let mut user = crate::tui::app::DisplayMessage::system("用户请求");
        user.role = "user".into();
        app.push_display_message(user);
        app.push_display_message(crate::tui::app::DisplayMessage::system("private"));
        app.streaming_tool_calls.push(crate::message::ToolCall {
            id: "a".into(),
            name: "read".into(),
            input: json!({"hidden":true}),
            ..Default::default()
        });
        app.streaming.streaming_text = "回复".repeat(200);
        let mut data = json!({});
        let mut live = Live::default();
        live.capture(&app, &id, &mut data);
        assert!(data["treeLive"].is_null());
        live.watching.store(true, Ordering::Relaxed);
        live.capture(&app, &id, &mut data);
        let tail = &data["treeLive"];
        assert_eq!(tail["baseRevision"], "base");
        let rows = tail["entries"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["role"], "user");
        assert_eq!(rows[1]["role"], "read");
        assert_eq!(rows[2]["current"], true);
        assert_eq!(rows[2]["text"].as_str().unwrap().chars().count(), 180);
        assert!(!tail.to_string().contains("hidden"));
        app.herdr_panels.get_mut().session = id.clone();
        let mut done = crate::tui::app::DisplayMessage::system("result: {}");
        done.role = "tool".into();
        done.tool_data = Some(crate::message::ToolCall {
            name: "terminal".into(),
            id: "done".into(),
            input: json!({"intent":"检查进程", "command":"hidden"}),
            ..Default::default()
        });
        // Remote and local events extract intent before display storage compacts input.
        done.tool_data.as_mut().unwrap().refresh_intent_from_input();
        app.push_display_message(done);
        let updated = preview(&app, &id);
        assert_eq!(updated["entries"][1]["intent"], "检查进程");
        assert!(!updated.to_string().contains("hidden"));
        app.herdr_panels.get_mut().live = live;
        app.poll_herdr_tree();
        assert!(app.herdr_panels.borrow().live.dirty);
        app.is_processing = false;
        app.poll_herdr_tree();
        app.poll_herdr_tree();
        assert!(app.herdr_panels.borrow().live.preview.is_none());
    }

    #[test]
    fn herdr_tree_split_unicode_and_session_binding() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut bridge = Bridge::new(dir.path(), "t1", tx);
        let tree = json!({"session":"s","revision":"ab","entries":["中文".repeat(90000)]});
        let mut data = json!({"context":{"session":"s"},"tree":tree});
        std::fs::write(&bridge.command, br#"{"op":"drop","session":"other"}"#).unwrap();
        bridge.sync(&mut data, Some(&tree));
        assert!(rx.try_recv().is_err());
        assert_eq!(data["tree"]["parts"], 2);
        let mut raw = String::new();
        for i in 0..2 {
            let path = dir.path().join(format!("t1.tree-ab-{i}.json"));
            raw.push_str(&serde_json::from_slice::<String>(&std::fs::read(path).unwrap()).unwrap());
        }
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), tree);
        drop(bridge);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
