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
        let safe = crate::message::redact_secrets(content);
        let text: String = safe.trim_start().chars().take(180).collect();
        let intent = intent.map(|s| {
            crate::message::redact_secrets(s).chars().take(180).collect::<String>()
        });
        let mut row = json!({"id":id,"role":role,"text":text,"intent":intent,"current":false});
        if let Some(tool_id) = id.strip_prefix("live-tool-") {
            row["toolId"] = json!(tool_id);
        }
        if content.trim_start().chars().nth(180).is_some() {
            row["truncated"] = json!(true);
        }
        entries.push(row);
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
                "user" | "assistant" | "summary" if !m.content.is_empty() => {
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
    crate::session::Session::annotate_tree_entries(&mut entries);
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
            || self.tree.receipt["state"] == "accepted"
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
    deferred: Option<Value>,
    current: TreeParts,
    pending: Option<TreeParts>,
}

#[derive(Default)]
struct TreeParts {
    meta: Value,
    files: Vec<PathBuf>,
}

impl Drop for TreeParts {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

impl Bridge {
    fn forward_command(&mut self, data: &mut Value) {
        use std::sync::mpsc::TrySendError;
        let action = self.deferred.take().or_else(|| {
            let raw = std::fs::read(&self.command).ok()?;
            std::fs::remove_file(&self.command).ok()?;
            serde_json::from_slice(&raw).ok()
        });
        let Some(action) = action.filter(|a| a["session"] == data["context"]["session"]) else {
            return;
        };
        match self.tx.try_send(action) {
            Ok(()) => {}
            Err(TrySendError::Full(action)) => self.deferred = Some(action),
            Err(TrySendError::Disconnected(action)) => {
                data["treeAck"] = json!({"requestId":action["requestId"],"session":action["session"],
                    "state":"error","message":"会话树连接已断开，请重新打开"});
            }
        }
    }

    pub(super) fn new(dir: &Path, id: &str, tx: SyncSender<Value>) -> Self {
        let command = dir.join(format!("{id}.tree-command.json"));
        // Terminal addresses are reused after a restart.
        let _ = std::fs::remove_file(&command);
        Self {
            command,
            tx,
            deferred: None,
            current: TreeParts::default(),
            pending: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.pending = None;
        self.current = TreeParts::default();
    }

    pub(super) fn finish_publish(&mut self, published: bool) {
        if let Some(next) = self.pending.take()
            && published
        {
            self.current = next;
        }
    }

    pub(super) fn sync(&mut self, data: &mut Value, snapshot: Option<&Value>) {
        self.forward_command(data);
        self.pending = None;
        let tree = snapshot.unwrap_or(&Value::Null);
        let session = data["context"]["session"].as_str().unwrap_or_default();
        let Some(revision) = tree["revision"]
            .as_str()
            .filter(|s| safe_id(s) && !session.is_empty() && tree["session"] == session)
        else {
            self.pending = Some(TreeParts::default());
            data["tree"] = Value::Null;
            return;
        };
        let same = self.current.meta["session"] == session;
        // File names contain only the revision. Never overwrite visible parts.
        if !self.current.files.is_empty() && self.current.meta["revision"] == revision {
            if same {
                data["tree"] = self.current.meta.clone();
                data["tree"]["error"] = tree["error"].clone();
            } else {
                self.pending = Some(TreeParts::default());
                data["tree"] = json!({"error":"无法写入会话树"});
            }
            return;
        }
        match self.stage(tree, revision) {
            Ok(next) => {
                data["tree"] = next.meta.clone();
                self.pending = Some(next);
            }
            Err(_) if same => data["tree"] = self.current.meta.clone(),
            Err(_) => {
                self.pending = Some(TreeParts::default());
                data["tree"] = json!({"error":"无法写入会话树"});
            }
        }
    }

    fn stage(&self, tree: &Value, revision: &str) -> std::io::Result<TreeParts> {
        // The desktop SDK caps each read at 1 MiB. Allow for JSON escaping.
        const LIMIT: usize = 384 * 1024;
        let raw = serde_json::to_string(tree)?;
        let mut next = TreeParts::default();
        if raw.len() <= LIMIT {
            next.meta = tree.clone();
            return Ok(next);
        }
        let mut rest = raw.as_str();
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(rest.floor_char_boundary(LIMIT));
            let path = self
                .command
                .with_extension("")
                .with_extension(format!("tree-{revision}-{}.json", next.files.len()));
            publish(&path, &mut Vec::new(), &json!(chunk))?;
            next.files.push(path);
            rest = tail;
        }
        next.meta = json!({"session":tree["session"],"revision":revision,
            "parts":next.files.len(),"error":tree["error"]});
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn herdr_tree_command_backpressure_and_session_switch() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(json!({"op":"list"})).unwrap();
        let mut bridge = Bridge::new(dir.path(), "t1", tx);
        let mut data = json!({"context":{"session":"s"}});
        let command = json!({"session":"s","op":"jump","requestId":"a"});
        std::fs::write(&bridge.command, command.to_string()).unwrap();
        bridge.forward_command(&mut data);
        assert_eq!(rx.try_recv().unwrap()["op"], "list");
        bridge.forward_command(&mut data);
        assert_eq!(rx.try_recv().unwrap(), command);
        bridge.forward_command(&mut data);
        assert!(rx.try_recv().is_err());
        bridge.deferred = Some(command.clone());
        data["context"]["session"] = json!("other");
        bridge.forward_command(&mut data);
        assert!(rx.try_recv().is_err());
        drop(rx);
        data["context"]["session"] = json!("s");
        bridge.deferred = Some(command);
        bridge.forward_command(&mut data);
        assert_eq!(data["treeAck"]["state"], "error");
    }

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
        assert_eq!(rows[1]["kind"], "tool");
        assert_eq!(rows[1]["ownerId"], rows[0]["id"]);
        assert_eq!(rows[0]["group"]["tools"], 1);
        assert_eq!(rows[2]["group"]["containsCurrent"], true);
        assert_eq!(rows[2]["truncated"], true);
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
    fn herdr_tree_publish_failure_retries_and_isolates_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t1.json");
        let blocked = dir.path().join("blocked.json");
        std::fs::create_dir(&blocked).unwrap();
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let mut bridge = Bridge::new(dir.path(), "t1", tx);
        let mut history = super::super::HistoryParts::default();
        let mut previous = Vec::new();
        let mut update = |session: &str, revision: &str, target: &Path| {
            let tree =
                json!({"session":session,"revision":revision,"entries":["测".repeat(180000)]});
            let mut data = json!({"context":{"session":session},"overview":revision});
            bridge.sync(&mut data, Some(&tree));
            let result = history.publish_snapshot(target, &mut previous, data, SystemTime::now());
            bridge.finish_publish(result.is_ok());
            assert_eq!(result.is_ok(), target == path.as_path());
            serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap()
        };
        let first = update("s", "a", &path);
        let old = path.with_extension("tree-a-0.json");
        let bytes = std::fs::read(&old).unwrap();
        let partial = path.with_extension("tree-b-0.json");
        let obstacle = path.with_extension("tree-b-1.json");
        std::fs::create_dir(&obstacle).unwrap();
        let fallback = update("s", "b", &path);
        assert_eq!(fallback["overview"], "b");
        assert_eq!(fallback["tree"], first["tree"]);
        assert!(!partial.exists());
        std::fs::remove_dir(&obstacle).unwrap();
        assert_eq!(update("s", "b", &blocked), fallback);
        assert_eq!(std::fs::read(&old).unwrap(), bytes);
        assert!(path.with_extension("tree-a-1.json").is_file());
        assert!(!partial.exists() && !obstacle.exists());
        assert_eq!(update("s", "b", &path)["tree"]["parts"], 2);
        assert!(!old.exists() && partial.is_file() && obstacle.is_file());
        let switched = update("other", "b", &path);
        assert!(switched["tree"]["parts"].is_null());
        assert!(!partial.exists() && !obstacle.exists());
        assert_eq!(update("other", "b", &path)["tree"]["session"], "other");
        std::fs::create_dir(path.with_extension("tree-c-1.json")).unwrap();
        let failed = update("third", "c", &path);
        assert!(failed["tree"]["session"].is_null());
        assert!(!partial.exists() && !obstacle.exists());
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
