//! Public session activity. Clients read immutable snapshots, never tool transcripts.
use crate::{
    storage,
    todo::{TodoItem, TodoPlan},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Feed {
    pub revision: u64,
    pub current: String,
    pub objectives: Vec<Objective>,
    pub nodes: Vec<Node>,
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Objective {
    pub id: String,
    pub title: String,
    pub status: String,
    pub tasks: Vec<Task>,
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub phase: u32,
    pub depends_on: Vec<String>,
    pub owner: String,
    pub reason: String,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub seq: u64,
    pub at: i64,
    pub objective_id: String,
    pub status: String,
    pub task_ids: Vec<String>,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub metric: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub verification: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    pub source: String,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    pub objective: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub events: Vec<Event>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Event {
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub metric: String,
    pub verification: String,
    pub evidence: String,
    pub task_ids: Vec<String>,
    pub source: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retries_and_objective_switches_preserve_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("feed.json");
        let first: Input = serde_json::from_value(
            serde_json::json!({"objective":"a","title":"Alpha","events":[{"kind":"decision","title":"Keep position","source":"decision1","metric":"38 px → 10 px","verification":"两档缩放通过","evidence":"位置截图"}]}),
        )?;
        update(&path, &first, None)?;
        let rev = read(&path)?.revision;
        update(&path, &first, None)?;
        assert_eq!(read(&path)?.revision, rev);
        update(
            &path,
            &Input {
                objective: Some("b".into()),
                ..Default::default()
            },
            None,
        )?;
        let feed = read(&path)?;
        assert_eq!(feed.objectives.len(), 2);
        assert_eq!(feed.nodes.len(), 1);
        assert_eq!(feed.nodes[0].objective_id, "a");
        assert_eq!(feed.current, "b");
        assert_eq!(
            feed.nodes[0].description(),
            "38 px → 10 px\n两档缩放通过\n位置截图"
        );
        assert_eq!(owner_label("session_hog_124_xyz"), "hog");
        Ok(())
    }
    #[test]
    fn replacement_plan_preserves_closed_goal() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut task: TodoItem = serde_json::from_value(
            serde_json::json!({"id":"a","content":"Build","priority":"high","status":"completed"}),
        )?;
        feed.apply(
            &Input {
                status: Some("completed".into()),
                ..Default::default()
            },
            Some((&plan, &[task.clone()])),
        )?;
        task.id = "b".into();
        task.status = "in_progress".into();
        feed.apply(&Input::default(), Some((&plan, &[task])))?;
        assert_eq!(feed.objectives[0].tasks[0].id, "a");
        assert_eq!(feed.objective().unwrap().status, "in_progress");
        assert_eq!(feed.objectives.len(), 2);
        Ok(())
    }
    #[test]
    fn worker_is_atomic_and_invalid_reference_does_not_publish() -> Result<()> {
        let mut feed = Feed::default();
        let mut task: TodoItem = serde_json::from_value(
            serde_json::json!({"id":"a","content":"Build","priority":"high","status":"in_progress","assigned_to":"worker"}),
        )?;
        let input = Input::default();
        let plan = TodoPlan::default();
        feed.apply(&input, Some((&plan, &[task.clone()])))?;
        let id = feed.nodes[0].id.clone();
        task.status = "completed".into();
        feed.apply(&input, Some((&plan, &[task])))?;
        assert_eq!(feed.nodes.len(), 1);
        assert_eq!(feed.nodes[0].id, id);
        assert_eq!(feed.nodes[0].status, "completed");
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("t.json");
        assert!(
            update(
                &p,
                &Input {
                    events: vec![Event {
                        title: "Unknown".into(),
                        task_ids: vec!["bad".into()],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                None
            )
            .is_err()
        );
        assert!(!p.exists());
        Ok(())
    }
}
impl Node {
    pub fn description(&self) -> String {
        [
            &self.metric,
            &self.detail,
            &self.verification,
            &self.evidence,
        ]
        .into_iter()
        .filter(|v| !v.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
    }
}
fn owner_label(owner: &str) -> &str {
    owner
        .strip_prefix("session_")
        .and_then(|s| s.split_once('_'))
        .map(|(name, _)| name)
        .unwrap_or(owner)
}
fn public(s: &str) -> String {
    crate::message::redact_secrets(s.trim())
}
impl From<&TodoItem> for Task {
    fn from(t: &TodoItem) -> Self {
        let mut reason = String::new();
        let status = if matches!(t.status.as_str(), "completed" | "cancelled" | "failed") {
            &t.status[..]
        } else if let Some(auth) = &t.requires_user_auth {
            reason = public(&auth.reason);
            "needs_user"
        } else if !t.blocked_by.is_empty() {
            reason = t.blocked_by.join(", ");
            "blocked"
        } else if !t.waiting_on.is_empty() {
            reason = public(t.waiting_reason.as_deref().unwrap_or_default());
            "waiting"
        } else {
            &t.status[..]
        };
        Self {
            id: t.id.clone(),
            title: public(&t.content),
            status: status.into(),
            reason,
            phase: t.stage.unwrap_or(1),
            depends_on: t.blocked_by.clone(),
            owner: t
                .assigned_to
                .clone()
                .filter(|o| o != "@self")
                .unwrap_or_default(),
        }
    }
}
fn path(session: &str) -> Result<PathBuf> {
    ensure!(!session.trim().is_empty(), "missing timeline session");
    Ok(storage::jcode_dir()?
        .join("timeline")
        .join(format!("{:x}.json", Sha256::digest(session.as_bytes()))))
}
fn read(p: &Path) -> Result<Feed> {
    if p.try_exists()? {
        storage::read_json(p)
    } else {
        Ok(Feed::default())
    }
}
pub fn load(session: &str) -> Result<Feed> {
    let mut feed = read(&path(session)?)?;
    for node in &mut feed.nodes {
        if node.kind == "delegation" && node.detail.starts_with("session_") {
            node.detail = owner_label(&node.detail).to_owned();
        }
    }
    Ok(feed)
}
impl Feed {
    pub fn objective(&self) -> Option<&Objective> {
        self.objectives.iter().find(|o| o.id == self.current)
    }
    fn push(&mut self, mut node: Node) {
        node.objective_id = self.current.clone();
        if !node.source.is_empty()
            && let Some(old) = self
                .nodes
                .iter()
                .find(|n| n.objective_id == self.current && n.source == node.source)
        {
            if node.kind != "delegation" || (old.status == node.status && old.title == node.title) {
                return;
            }
            node.id = old.id.clone();
            self.nodes.retain(|n| n.id != node.id);
        }
        self.revision += 1;
        node.seq = self.revision;
        node.at = chrono::Utc::now().timestamp();
        if node.id.is_empty() {
            node.id = format!("n{}", self.revision)
        }
        self.nodes.push(node);
    }
    fn apply(&mut self, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
        let default_title =
            plan.and_then(|(p, _)| p.title.as_deref().or(p.user_intention.as_deref()));
        let mut id = input
            .objective
            .clone()
            .unwrap_or_else(|| self.current.clone());
        // An implicit replacement plan after a closed goal must not rewrite its history.
        if input.objective.is_none()
            && let Some(previous) = self.objective()
            && matches!(previous.status.as_str(), "completed" | "cancelled")
            && let Some((_, items)) = plan
            && !items.is_empty()
            && !items
                .iter()
                .any(|item| previous.tasks.iter().any(|t| t.id == item.id))
        {
            id = format!("plan-{}", self.revision + 1);
        }
        if id.is_empty() {
            id = "main".into()
        }
        let switched = id != self.current;
        self.current = id.clone();
        let old = self.objective().cloned();
        let mut obj = old.clone().unwrap_or_else(|| Objective {
            id,
            title: public(default_title.unwrap_or("当前目标")),
            status: "in_progress".into(),
            tasks: vec![],
        });
        if let Some(title) = &input.title {
            obj.title = public(title)
        } else if input.objective.is_none()
            && obj.id == "main"
            && let Some(title) = default_title
        {
            obj.title = public(title)
        }
        if let Some(status) = &input.status {
            obj.status = status.clone()
        }
        if let Some((_, items)) = plan {
            let tasks: Vec<_> = items.iter().map(Task::from).collect();
            for task in &tasks {
                let prev = obj.tasks.iter().find(|t| t.id == task.id);
                if prev == Some(task) {
                    continue;
                }
                let delegated = !task.owner.is_empty();
                if prev.is_none() && task.status == "pending" && !delegated {
                    continue;
                }
                let mut node = Node {
                    kind: "task".into(),
                    title: task.title.clone(),
                    task_ids: vec![task.id.clone()],
                    detail: task.reason.clone(),
                    status: task.status.clone(),
                    ..Default::default()
                };
                if delegated {
                    node.kind = "delegation".into();
                    node.source = format!("worker:{}:{}", task.id, task.owner);
                    node.detail = owner_label(&task.owner).to_owned()
                }
                self.push(node);
            }
            obj.tasks = tasks;
        }
        if switched || old.as_ref() != Some(&obj) {
            self.revision += 1;
        }
        for event in &input.events {
            ensure!(
                !event.title.trim().is_empty(),
                "activity event requires a public title"
            );
            let mut ids = vec![];
            for key in &event.task_ids {
                let matches: Vec<_> = obj
                    .tasks
                    .iter()
                    .filter(|t| &t.id == key || &t.title == key)
                    .collect();
                ensure!(
                    matches.len() == 1,
                    "unknown or ambiguous timeline task: {key}"
                );
                ids.push(matches[0].id.clone())
            }
            let source = if event.source.is_empty() {
                String::new()
            } else {
                format!("agent:{}", event.source)
            };
            self.push(Node {
                kind: event.kind.clone(),
                title: public(&event.title),
                detail: public(&event.detail),
                metric: public(&event.metric),
                verification: public(&event.verification),
                evidence: public(&event.evidence),
                source,
                task_ids: ids,
                ..Default::default()
            });
        }
        if let Some(o) = self.objectives.iter_mut().find(|o| o.id == obj.id) {
            *o = obj
        } else {
            self.objectives.push(obj)
        }
        Ok(())
    }
}
pub fn schema() -> serde_json::Value {
    serde_json::json!({"type":"object","additionalProperties":false,
"description":"Publish public milestones with or without task edits. Keep the same objective key for follow-ups. No private reasoning or worker internals.",
"properties":{"objective":{"type":"string","minLength":1},"title":{"type":"string","minLength":1},"status":{"type":"string","enum":["in_progress","completed","needs_review","blocked","cancelled"]},
"events":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["kind","title"],"properties":{
"kind":{"type":"string","enum":["request","discovery","decision","plan","progress","verification","result"]},"title":{"type":"string","minLength":1},"detail":{"type":"string"},
"metric":{"type":"string","description":"Observed result with units, e.g. 38 px → 10 px. Omit if unknown."},
"verification":{"type":"string","description":"Checks performed, outcomes and remaining limits"},
"evidence":{"type":"string","description":"Public evidence reference, e.g. artifact name or commit"},"source":{"type":"string","description":"Stable event key for retries"},"task_ids":{"type":"array","items":{"type":"string"},"description":"Task IDs or unique names"}}}}}})
}
pub fn validate(session: &str, input: &Input, plan: &TodoPlan, items: &[TodoItem]) -> Result<()> {
    load(session)?.apply(input, Some((plan, items)))
}
fn update(p: &Path, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
    storage::ensure_dir(p.parent().unwrap())?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p.with_extension("lock"))?;
    guard.lock()?;
    let mut feed = read(p)?;
    let old = feed.revision;
    feed.apply(input, plan)?;
    if feed.revision != old {
        storage::write_json_secret(p, &feed)?
    }
    Ok(())
}
// Mirrored worker saves bypass the agent tool. Read under the writer lock
// so a delayed notification cannot undo a later save.
pub(crate) fn sync_workers(session: &str) -> Result<()> {
    let write = crate::todo::TodoWrite::lock(session)?;
    let todos = write.load()?;
    record(
        session,
        &Input::default(),
        Some((&TodoPlan::default(), &todos)),
    )
}
pub fn record(session: &str, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
    update(&path(session)?, input, plan)?;
    crate::timeline_reports::schedule(session);
    Ok(())
}
