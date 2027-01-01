//! Read-only Herdr Core panel snapshots. The UI never probes the filesystem.
mod context;
mod documents;
mod tree;
use super::App;
use crate::tui::TuiState as _;
use crate::tui::info_widget::{GitInfo, format_tokens, short_age};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type PanelUpdate = (
    Value,
    context::Projection,
    Option<Value>,
    Option<Arc<Value>>,
);

#[derive(Default)]
pub(super) struct Panels {
    enabled: Arc<AtomicBool>,
    documents: Arc<AtomicBool>,
    sender: Option<SyncSender<Option<PanelUpdate>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    live: tree::Live,
    tree_commands: Option<std::sync::mpsc::Receiver<Value>>,
    pub(super) tree_rejection: Value,
    checked: Option<Instant>,
    session: String,
    workers: String,
    last_open: u128,
    panel_action: Option<(&'static str, u64)>,
}

pub(super) fn take_action() -> Option<Value> {
    let id = jcode_env::var("HC_TERMINAL_ID").ok()?;
    if !safe_id(&id) {
        return None;
    }
    let p = crate::storage::jcode_dir()
        .ok()?
        .join("herdr-panels")
        .join(format!("{id}.timeline-action.json"));
    let v = crate::storage::read_json(&p).ok()?;
    std::fs::remove_file(p).ok()?;
    Some(v)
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
        let (tx, rx) = sync_channel::<Option<PanelUpdate>>(1);
        let (commands, inbox) = sync_channel(1);
        self.tree_commands = Some(inbox);
        let enabled = self.enabled.clone();
        let documents = self.documents.clone();
        let watching = self.live.watching.clone();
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
                let mut watch =
                    tree::Watch::new(directory.join(format!("{id}.tree-watch.json")), watching);
                let mut tree = tree::Bridge::new(&directory, &id, commands);
                let mut history = HistoryParts::default();
                let mut composition = context::Composition::default();
                let mut docs = documents::Writer::new(&directory, &id, documents);
                for snapshot in rx {
                    let active = marker.is_file();
                    enabled.store(active, Ordering::Relaxed);
                    if !active {
                        cleanup(&path, &mut previous);
                        docs.clear();
                        tree.clear();
                        watch.clear();
                        history = HistoryParts::default();
                    } else if let Some((mut value, projection, pages, snapshot)) = snapshot {
                        watch.sync(&mut value);
                        tree.sync(&mut value, snapshot.as_deref());
                        docs.attach(&mut value, pages);
                        composition.attach(&mut value, projection);
                        if let Some(session) = value["context"]["session"].as_str()
                            && let Ok(feed) = crate::timeline_feed::load(session)
                        {
                            let reports =
                                crate::timeline_reports::load(session).unwrap_or_default();
                            attach_timeline(&mut value, &feed, &reports);
                        }
                        let result = history.publish_snapshot(
                            &path,
                            &mut previous,
                            value,
                            SystemTime::now(),
                        );
                        tree.finish_publish(result.is_ok());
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
            self.live.reset();
        }
        if let Some(tx) = &self.sender {
            let snapshot = self.enabled().then(|| {
                let mut data = snapshot(app, title, &self.workers);
                data["panel"] = json!(self.panel_action);
                data["timelineLabel"] = json!(super::timeline_agents::session_label(app));
                data["timelineThread"] = app.journal.panel_thread(session);
                data["timelineModel"] = json!(app.journal.report_model());
                data["treeNumber"] = json!(app.tree_number);
                data["treeReceipts"] = json!(true);
                data["treeDetails"] = json!(true);
                if app.tree.panel_detail["session"] == session {
                    data["treeDetail"] = app.tree.panel_detail.clone();
                }
                for (key, receipt) in [
                    ("treeAck", &app.tree.receipt),
                    ("treeRejected", &self.tree_rejection),
                ] {
                    if receipt["session"] == session {
                        data[key] = receipt.clone();
                    }
                }
                let tree = app
                    .tree_snapshot
                    .as_ref()
                    .filter(|t| t["session"] == session)
                    .cloned();
                self.live.capture(app, session, &mut data);
                let projection = context::Projection::capture(app, session, &mut data);
                (
                    data,
                    projection,
                    documents::capture(&app.side_panel, session),
                    tree,
                )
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

fn git_rows(info: Option<&GitInfo>, now: i64) -> (Vec<Value>, Option<usize>, Vec<Value>) {
    let Some(info) = info else {
        return (Vec::new(), None, Vec::new());
    };
    let commits = info
        .recent_commits
        .iter()
        .map(|commit| {
            json!({
                "hash": commit.hash, "subject": commit.subject,
                "age": short_age(now.saturating_sub(commit.timestamp)),
            })
        })
        .collect();
    let unpushed = info
        .ahead
        .max(info.recent_commits.iter().filter(|c| c.unpushed).count());
    let files = info.dirty_files.iter().map(|file| json!({
        "path": file.path, "status": file.status, "added": file.added, "removed": file.removed,
    })).collect();
    (commits, Some(unpushed), files)
}

fn usage_summary(input: u64, output: u64, partial: bool, priced: bool) -> String {
    if !partial && input == 0 && output == 0 {
        return String::new();
    }
    let count = |n| {
        if partial && n == 0 {
            "?".to_owned()
        } else {
            format_tokens(n)
        }
    };
    let note = if partial {
        " · partial tokens"
    } else if !priced {
        " · price unknown"
    } else {
        ""
    };
    format!("{} in ↑ {} out{note}", count(input), count(output))
}

fn worker_progress<'a>(statuses: impl Iterator<Item = &'a str>) -> Option<String> {
    let (done, total) = statuses.fold((0, 0), |(done, total), s| {
        (done + usize::from(s == "completed"), total + 1)
    });
    (total > 0).then(|| format!("{done}/{total}"))
}

struct WorkerTask<'a> {
    session: &'a str,
    name: Option<&'a str>,
    task: &'a str,
    status: &'a str,
    blocked: Option<&'a str>,
    wait: Option<&'a str>,
    progress: Option<String>,
    activity: Option<&'a str>,
    activity_age_secs: Option<u64>,
}

impl WorkerTask<'_> {
    fn snapshot(self, now_secs: Option<u64>) -> Value {
        let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let nonempty = |s: &&str| !s.trim().is_empty();
        let terminal = matches!(
            self.status,
            "completed"
                | "done"
                | "failed"
                | "crashed"
                | "stopped"
                | "cancelled"
                | "canceled"
                | "error"
                | "disconnected"
                | "stalled"
                | "unresponsive"
                | "offline"
        );
        let blocked = self.blocked.filter(nonempty);
        let wait = self.wait.filter(nonempty);
        let (status, reason) = match self.status {
            status if terminal => (status, None),
            "waiting_network" => (self.status, blocked.or(wait)),
            "blocked" => (self.status, blocked.or(wait)),
            // Only ordinary live states may be superseded by a scoped wait.
            "running" | "streaming" | "thinking" | "working" | "waiting" | "idle" | "spawned"
            | "ready" | "in_progress" | "pending" | "" => match blocked {
                Some(reason) => ("blocked", Some(reason)),
                None if wait.is_some() => ("waiting", wait),
                None => (self.status, None),
            },

            status => (status, None),
        };
        // Unix seconds estimated from the last tool/token age, never the status age.
        let last_activity = self
            .activity_age_secs
            .and_then(|age| now_secs?.checked_sub(age));
        // Use task text only. Runtime detail and output can contain logs.
        json!({
            "session": self.session,
            "label": clean(self.name.filter(nonempty).unwrap_or(self.session)),
            "task": clean(self.task), "status": status,
            "reason": reason.map(clean), "progress": self.progress,
            "activity": self.activity.filter(|s| !terminal && !s.trim().is_empty()).map(clean),
            "lastActivity": last_activity,
        })
    }
}

fn worker_tasks(app: &App) -> Vec<Value> {
    let mut tasks = Vec::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    if let Some(current) = app.active_client_session_id() {
        for member in app.swarm_members_for_transcript() {
            if member.session_id == current {
                continue;
            }
            let todos = &member.todo_items;
            let active = todos.iter().find(|todo| todo.status == "in_progress");
            let label = [
                member.task_label.as_deref(),
                active.map(|todo| todo.content.as_str()),
                todos.first().map(|todo| todo.content.as_str()),
                member.friendly_name.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find(|text| !text.trim().is_empty())
            .unwrap_or("Worker");
            let runtime = &member.runtime;
            let progress = member
                .todo_progress
                .filter(|&(_, total)| total > 0)
                .map(|(done, total)| format!("{done}/{total}"))
                .or_else(|| worker_progress(runtime.todo_statuses.iter().map(String::as_str)))
                .or_else(|| worker_progress(todos.iter().map(|t| t.status.as_str())));
            tasks.push(
                WorkerTask {
                    session: &member.session_id,
                    name: member.friendly_name.as_deref(),
                    task: label,
                    status: &member.status,
                    blocked: runtime.todo_blocked_reason.as_deref(),
                    wait: runtime.wait_reason.as_deref(),
                    progress,
                    activity: active.map(|t| t.content.as_str()),
                    activity_age_secs: runtime.activity_age_secs,
                }
                .snapshot(now),
            );
        }
    }
    if app.remote_todos_payload.is_some() {
        let state = app.current_todo_state();
        let mut agents = state.3.clone();
        crate::tui::ui::assign_gateway_icons(&state.0, &mut agents);
        for agent in agents {
            if agent.gateway_icon.is_none() || agent.status.is_empty() {
                continue;
            }
            let assigned = state
                .0
                .iter()
                .filter(|todo| todo.assigned_to.as_ref() == Some(&agent.session_id));
            let progress = worker_progress(agent.todo_statuses.iter().map(String::as_str))
                .or_else(|| worker_progress(assigned.clone().map(|t| t.status.as_str())));
            let current = assigned.min_by_key(|todo| match todo.status.as_str() {
                "in_progress" => 0,
                "completed" => 2,
                _ => 1,
            });
            let label = current
                .map(|todo| {
                    todo.group
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&todo.content)
                })
                .unwrap_or("Worker");
            let unfinished = current.filter(|t| t.status != "completed");
            tasks.push(
                WorkerTask {
                    session: &agent.session_id,
                    name: agent.name.as_deref(),
                    task: label,
                    status: &agent.status,
                    blocked: unfinished
                        .and_then(|t| t.requires_user_auth.as_ref())
                        .map(|auth| auth.reason.as_str()),
                    wait: agent
                        .wait_reason
                        .as_deref()
                        .or_else(|| unfinished.and_then(|t| t.waiting_reason.as_deref())),
                    progress,
                    activity: unfinished
                        .filter(|t| t.status == "in_progress")
                        .map(|t| t.content.as_str()),
                    activity_age_secs: agent.activity_age_secs,
                }
                .snapshot(now),
            );
        }
    }
    tasks
}

// The desktop SDK limits each read to 1 MiB. Keep large histories out of
// the shared snapshot so Context and the floating cards stay independent.
#[derive(Default)]
struct HistoryParts {
    bytes: Vec<u8>,
    files: Vec<std::path::PathBuf>,
    version: String,
}
impl Drop for HistoryParts {
    fn drop(&mut self) {
        for path in &self.files {
            let _ = std::fs::remove_file(path);
        }
    }
}
impl HistoryParts {
    fn publish_snapshot(
        &mut self,
        path: &Path,
        previous: &mut Vec<u8>,
        mut value: Value,
        now: SystemTime,
    ) -> std::io::Result<()> {
        let next = match self.split(path, &mut value["timeline"], now) {
            Ok(next) => next,
            Err(_) => {
                // Only reuse the last successfully published timeline for this session.
                let session = value["context"]["session"].as_str().filter(|s| !s.is_empty());
                let fallback = session.and_then(|id| {
                    let mut old = serde_json::from_slice::<Value>(previous).ok()?;
                    (old["context"]["session"] == id).then(|| old["timeline"].take())
                });
                value["timeline"] = fallback.unwrap_or_default();
                value["timeline"].is_null().then(Self::default)
            }
        };
        // Keep old files alive until the new snapshot is visible.
        publish(path, previous, &value)?;
        if let Some(next) = next {
            *self = next;
        }
        Ok(())
    }

    fn split(
        &self,
        path: &Path,
        timeline: &mut Value,
        now: SystemTime,
    ) -> std::io::Result<Option<Self>> {
        let raw = serde_json::to_string(timeline)?;
        if raw.len() < 192 * 1024 {
            return Ok(Some(Self::default()));
        }
        if self.bytes != raw.as_bytes() {
            let mut next = Self::default();
            let stamp = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            next.version = stamp
                .max(self.version.parse::<u128>().unwrap_or_default() + 1)
                .to_string();
            let mut remaining = raw.as_str();
            while !remaining.is_empty() {
                let (chunk, tail) = remaining.split_at(remaining.floor_char_boundary(768 * 1024));
                let file = path.with_extension(format!(
                    "timeline-{}-{}.part",
                    next.version,
                    next.files.len()
                ));
                publish_bytes(&file, &mut Vec::new(), chunk.as_bytes().to_vec())?;
                next.files.push(file);
                remaining = tail;
            }
            next.bytes = raw.into_bytes();
            *timeline = json!({"version":next.version,"parts":next.files.len()});
            return Ok(Some(next));
        }
        *timeline = json!({"version":self.version,"parts":self.files.len()});
        Ok(None)
    }
}
fn attach_timeline(
    value: &mut Value,
    feed: &crate::timeline_feed::Feed,
    reports: &[crate::timeline_reports::Report],
) {
    let mut timeline = json!(feed);
    timeline["thread"] = value["timelineThread"].take();
    timeline["label"] = value["timelineLabel"].take();
    timeline["reports"] = json!(reports);
    timeline["projection"] = json!(feed.projection());
    if let Some(goal) = feed.objective() {
        timeline["todoSummary"] = json!(feed.todo_summary(goal));
        timeline["todoAttention"] = json!(goal.todo_attention());
    }
    let mut sources = serde_json::Map::new();
    for key in reports.iter().flat_map(|r| &r.node_ids) {
        if key.contains('@')
            && let Some(version) = feed.source(key)
        {
            let mut source = json!(version);
            source.as_object_mut().unwrap().remove("history");
            source["id"] = json!(key);
            sources.insert(key.clone(), source);
        }
    }
    timeline["sources"] = Value::Object(sources);
    timeline["reportModel"] = value["timelineModel"].take();
    value["timeline"] = timeline;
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
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let (commits, unpushed, files) = git_rows(super::helpers::cached_git_info().as_ref(), now);
    let (input, output) = app.observed_session_tokens();
    let priced = app.cost.price_available()
        && (app.cost.priced
            || app.cost.remote_call.receipt_usd().is_some()
            || app.streaming.response_output.pending_cost > 0.0);
    let usage = usage_summary(input, output, app.session_tokens_partial(), priced);
    let used = app.current_stream_context_tokens();
    let remaining = match used {
        Some(used) if app.context_limit > 0 => format!(
            "{} ctx left",
            crate::kv_cache_monitor::format_token_count(app.context_limit.saturating_sub(used))
        ),
        _ if app.streaming.streaming_context_stale || app.cost.remote_call.prompt_invalidated => {
            "context syncing".into()
        }
        _ => "context not reported".into(),
    };
    json!({
        "commits": commits,
        "unpushed": unpushed,
        "overview": {"usage": usage, "files": files, "remaining": remaining},
        "title": title,
        "model": app.remote_provider_model.as_deref().unwrap_or_default(),
        "effort": app.remote_reasoning_effort.as_deref().unwrap_or_default(),
        "used": used,
        "limit": app.context_limit,
        "compacting": app.remote_compacting,
        "compactionProgress": app.remote_compaction_progress,
        "compactionFailedTimeout": app.remote_compaction_failed_timeout,
        "tasks": tasks,
        "agents": app.worker_groups(),
        "workerTasks": worker_tasks(app),
        "workers": workers,
    })
}

fn publish(path: &Path, previous: &mut Vec<u8>, value: &Value) -> std::io::Result<()> {
    publish_bytes(path, previous, serde_json::to_vec(value)?)
}

fn publish_bytes(path: &Path, previous: &mut Vec<u8>, bytes: Vec<u8>) -> std::io::Result<()> {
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
    #[test]
    fn timeline_part_failure_keeps_panels_live_and_isolates_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t1.json");
        let mut history = HistoryParts::default();
        let mut previous = Vec::new();
        let mut update = |session: &str, revision: u64| {
            let value = json!({
                "context": {"session":session}, "overview":revision,
                "timeline": {"revision":revision,"detail":"x".repeat(800_000)}
            });
            // Windows SystemTime has 100 ns precision.
            let now = UNIX_EPOCH + Duration::from_nanos(revision * 100);
            history
                .publish_snapshot(&path, &mut previous, value, now)
                .unwrap();
            serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap()
        };
        let first = update("a", 1);
        assert_eq!(first["timeline"]["parts"], 2);
        for revision in [2, 3] {
            // Force persist to fail after one successful part write.
            std::fs::create_dir(path.with_extension(format!("timeline-{revision}00-1.part")))
                .unwrap();
        }
        let same = update("a", 2);
        assert_eq!(same["overview"], 2);
        assert_eq!(same["timeline"], first["timeline"]);
        assert!(path.with_extension("timeline-100-1.part").is_file());
        assert!(!path.with_extension("timeline-200-0.part").exists());
        let switched = update("b", 3);
        assert_eq!(switched["overview"], 3);
        assert!(switched["timeline"].is_null());
        assert!(!path.with_extension("timeline-100-1.part").exists());
        assert!(!path.with_extension("timeline-300-0.part").exists());
        assert_eq!(update("b", 4)["timeline"]["version"], "400");
    }

    #[test]
    fn timeline_live_large_snapshot_round_trips_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t1.json");
        let original = json!({"detail":"测量🐿️".repeat(170000)});
        let mut data = original.clone();
        let parts = HistoryParts::default()
            .split(&path, &mut data, SystemTime::now())
            .unwrap()
            .unwrap();
        assert!(parts.files.len() > 1);
        let joined = parts
            .files
            .iter()
            .map(|p| {
                let s = std::fs::read_to_string(p).unwrap();
                assert!(s.len() < 1024 * 1024);
                s
            })
            .collect::<String>();
        assert_eq!(serde_json::from_str::<Value>(&joined).unwrap(), original);
        let mut retry = original.clone();
        assert!(
            parts
                .split(&path, &mut retry, SystemTime::now())
                .unwrap()
                .is_none()
        );
        assert_eq!(retry, data);
        drop(parts);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
    #[test]
    fn timeline_panel_pins_report_sources_without_future_evidence() {
        use crate::timeline_feed::{Feed, Node};
        let old = Node {
            id: "n1".into(),
            seq: 1,
            title: "失败".into(),
            ..Default::default()
        };
        let feed = Feed {
            nodes: vec![Node {
                id: "n1".into(),
                seq: 2,
                title: "成功".into(),
                history: vec![old],
                ..Default::default()
            }],
            ..Default::default()
        };
        let report=serde_json::from_value(json!({"id":"r","minutes":15,"model":"","text":"失败","start":0,"end":900,"nodeIds":["n1@1","n1","n1@3"]})).unwrap();
        let mut data = json!({});
        attach_timeline(&mut data, &feed, &[report]);
        let sources = data["timeline"]["sources"].as_object().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources["n1@1"]["title"], "失败");
        assert_eq!(sources["n1@1"]["id"], "n1@1");
        let rows = data["timeline"]["projection"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "n1");
        assert_eq!(data["timeline"]["reports"][0]["id"], "r");
    }
    #[test]
    fn timeline_summary_uses_current_plan_and_public_completion_order() {
        use crate::timeline_feed::{Feed, Node, Objective, Task};
        let tasks = [
            ("a", "completed"),
            ("b", "pending"),
            ("c", "in_progress"),
            ("d", "completed"),
            ("e", "cancelled"),
        ]
        .into_iter()
        .map(|(id, status)| Task {
            id: id.into(),
            status: status.into(),
            ..Default::default()
        })
        .collect();
        let nodes = [
            ("g", "a", "task", 20),
            ("g", "d", "delegation", 10),
            ("old", "d", "task", 30),
            ("g", "d", "result", 40),
            ("g", "e", "task", 50),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (goal, task, kind, at))| Node {
            id: format!("n{i}"),
            objective_id: goal.into(),
            task_ids: vec![task.into()],
            kind: kind.into(),
            status: "completed".into(),
            at,
            ..Default::default()
        })
        .collect();
        let mut feed = Feed {
            current: "g".into(),
            objectives: vec![Objective {
                id: "g".into(),
                tasks,
                ..Default::default()
            }],
            nodes,
            ..Default::default()
        };
        let mut data = json!({});
        attach_timeline(&mut data, &feed, &[]);
        assert_eq!(data["timeline"]["todoSummary"], json!(["c", "a", "b"]));
        feed.nodes.clear();
        attach_timeline(&mut data, &feed, &[]);
        assert_eq!(data["timeline"]["todoSummary"], json!(["c", "b"]));
    }

    #[test]
    fn timeline_live_and_panel_share_ids_across_long_history() {
        use crate::timeline_feed::{Feed, Node, Objective};
        let mut app = App::new_for_remote(None);
        let feed = Feed {
            format_version: 1,
            revision: 80,
            current: "a".into(),
            objectives: vec![Objective {
                id: "a".into(),
                title: "定位".into(),
                ..Default::default()
            }],
            nodes: (1..=80)
                .map(|i| Node {
                    id: format!("n{i}"),
                    seq: i,
                    objective_id: "a".into(),
                    kind: "result".into(),
                    title: format!("坐标 {i}"),
                    ..Default::default()
                })
                .collect(),
        };
        let mut data = json!({"timelineLabel":"🐿️ squirrel"});
        attach_timeline(&mut data, &feed, &[]);
        let browser = &mut app.timeline.browser;
        browser.refresh(serde_json::from_value(data["timeline"].clone()).unwrap());
        browser.open = true;
        let label = data["timeline"]["label"].as_str().unwrap();
        assert_eq!(browser.selected().unwrap().id, "n80");
        assert!(browser.render().contains("坐标 80"));
        browser.cursor = 79;
        let text = browser.render();
        assert_eq!(browser.selected().unwrap().id, "n1");
        assert!(text.contains("坐标 1\t") && !text.contains("n1 ·"));
        assert_eq!(label, "🐿️ squirrel");
        assert_eq!(browser.feed.objective().unwrap().title, "定位");
        assert_eq!(data["timeline"]["nodes"][0]["id"], "n1");
    }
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
    fn panel_git_rows_preserve_cached_details() {
        use crate::tui::info_widget::{DirtyFile, RecentCommit};
        assert_eq!(git_rows(None, 0), (vec![], None, vec![]));
        assert_eq!(git_rows(Some(&GitInfo::default()), 0).1, Some(0));
        let info = GitInfo {
            ahead: 12,
            recent_commits: vec![RecentCommit {
                hash: "123abcd".into(),
                subject: "提交".into(),
                timestamp: 60,
                unpushed: true,
                ..Default::default()
            }],
            dirty_files: vec![
                DirtyFile {
                    status: 'M',
                    path: "src/a b.rs".into(),
                    added: Some(0),
                    removed: Some(3),
                    ..Default::default()
                },
                DirtyFile::new('?', "new.bin"),
            ],
            ..Default::default()
        };
        let (commits, unpushed, files) = git_rows(Some(&info), 180);
        assert_eq!(
            json!(commits),
            json!([{"hash":"123abcd","subject":"提交","age":"2m"}])
        );
        assert_eq!(unpushed, Some(12));
        assert_eq!(
            json!(files),
            json!([
                {"path":"src/a b.rs","status":"M","added":0,"removed":3},
                {"path":"new.bin","status":"?","added":null,"removed":null}
            ])
        );
    }

    #[test]
    fn panel_compaction_fields_follow_remote_state() {
        let mut app = App::new_for_remote(None);
        app.remote_compacting = true;
        app.remote_compaction_progress = Some((0, 3));
        let running = snapshot(&app, "test", "");
        assert_eq!(running["compactionProgress"], json!([0, 3]));
        assert_eq!(running["compactionFailedTimeout"], Value::Null);
        app.remote_compacting = false;
        app.remote_compaction_progress = None;
        app.remote_compaction_failed_timeout = Some(false);
        let failed = snapshot(&app, "test", "");
        assert_eq!(failed["compactionProgress"], Value::Null);
        assert_eq!(failed["compactionFailedTimeout"], false);
    }

    #[test]
    fn panel_overview_uses_session_counts() {
        let mut app = App::new_for_remote(None);
        app.remote_total_tokens = Some((39_100_000, 51_000));
        app.context_limit = 216_000;
        app.cost.remote_call.prompt_tokens = Some(0);
        let data = snapshot(&app, "test", "");
        assert!(data["commits"].is_array());
        assert!(data.get("unpushed").is_some());
        let overview = &data["overview"];
        assert!(overview["files"].is_array());
        assert_eq!(overview["usage"], "39.1M in ↑ 51.0K out · price unknown");
        assert_eq!(overview["remaining"], "216K ctx left");
        app.streaming.streaming_context_stale = true;
        assert_eq!(
            snapshot(&app, "test", "")["overview"]["remaining"],
            "context syncing"
        );
        assert_eq!(
            usage_summary(0, 1, true, false),
            "? in ↑ 1 out · partial tokens"
        );
        assert_eq!(usage_summary(2, 1, false, true), "2 in ↑ 1 out");
    }

    #[test]
    fn worker_tasks_prefer_labels_then_active_todos_over_runtime_details() {
        let mut app = App::new_for_remote(None);
        app.swarm_enabled = true;
        app.remote_session_id = Some("root".into());
        app.remote_swarm_members.push(
            serde_json::from_value(json!({
                "session_id": "child", "report_back_to_session_id": "root",
                "status": "running", "detail": "turn-step 3", "task_label": " 修复\n快照 ",
                "todo_items": [
                    {"content":"读取代码", "status":"completed"},
                    {"content":"添加测试", "status":"in_progress"}
                ]
            }))
            .unwrap(),
        );
        let data = snapshot(&app, "test", "");
        assert_eq!(data["agents"], json!(app.worker_groups()));
        assert_eq!(
            data["workerTasks"],
            json!([{"session":"child", "task":"修复 快照", "status":"running",
                "label":"child", "reason":null, "progress":"1/2", "activity":"添加测试", "lastActivity":null}])
        );
        app.remote_swarm_members[0].task_label = Some(" ".into());
        app.remote_swarm_members[0].status = "waiting".into();
        assert_eq!(
            snapshot(&app, "test", "")["workerTasks"],
            json!([{"session":"child", "task":"添加测试", "status":"waiting",
                "label":"child", "reason":null, "progress":"1/2", "activity":"添加测试", "lastActivity":null}])
        );
    }

    #[test]
    fn worker_task_terminal_overrides_block_and_wait() {
        let task = |status: &'static str| {
            super::WorkerTask {
                session: "child",
                name: Some(" Duck "),
                task: "Build",
                status,
                blocked: Some("Needs authentication"),
                wait: Some("Waiting for tests"),
                progress: Some("2/3".into()),
                activity: Some("Testing"),
                activity_age_secs: Some(12),
            }
            .snapshot(Some(1_700_000_000))
        };
        let blocked = task("running");
        assert_eq!(blocked["status"], "blocked");
        assert_eq!(blocked["label"], "Duck");
        assert_eq!(blocked["reason"], "Needs authentication");
        assert_eq!(blocked["lastActivity"], 1_699_999_988);
        for status in [
            "completed",
            "failed",
            "stopped",
            "crashed",
            "disconnected",
            "stalled",
        ] {
            let row = task(status);
            assert_eq!(row["status"], status);
            assert!(row["reason"].is_null());
            assert!(row["activity"].is_null());
        }
    }

    #[test]
    fn floating_workers_reopen_without_a_sidebar() {
        let mut app = App::new_for_remote(None);
        let empty = snapshot(&app, "test", "");
        assert_eq!(empty["tasks"], json!([]));
        assert_eq!(empty["agents"], json!([]));
        assert_eq!(empty["workerTasks"], json!([]));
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
