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
    fn build_task(id: &str) -> Result<TodoItem> {
        Ok(serde_json::from_value(serde_json::json!({
            "id":id,"content":"Build","priority":"high","status":"in_progress",
            "assigned_to":"worker"
        }))?)
    }

    #[test]
    fn stale_plan_stays_out_until_referenced() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut task = build_task("a")?;
        task.status = "completed".into();
        let items = [task];
        let snapshot = Some((&plan, items.as_slice()));
        feed.apply(
            &Input {
                status: Some("completed".into()),
                ..Default::default()
            },
            snapshot,
        )?;
        let mut next = Input {
            objective: Some("next".into()),
            ..Default::default()
        };
        feed.apply(&next, snapshot)?;
        let revision = feed.revision;
        feed.apply(&next, snapshot)?;
        feed.apply(&Input::default(), snapshot)?;
        assert_eq!(feed.revision, revision);
        assert!(feed.objective().unwrap().tasks.is_empty());
        assert_eq!(feed.nodes.len(), 1);
        next.events.push(Event {
            kind: "progress".into(),
            title: "Reuse".into(),
            task_ids: vec!["Build".into()],
            ..Default::default()
        });
        feed.apply(&next, snapshot)?;
        feed.merge_legacy_plans();
        assert_eq!(feed.objective().unwrap().tasks.len(), 1);
        assert_eq!(feed.nodes.last().unwrap().task_ids, ["a"]);
        Ok(())
    }

    #[test]
    fn legacy_completed_copy_requires_exact_mirrors() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut task = build_task("a")?;
        task.status = "completed".into();
        let mut other = build_task("b")?;
        other.status = "completed".into();
        let items = [task, other];
        for key in ["first", "second"] {
            feed.apply(
                &Input {
                    objective: Some(key.into()),
                    events: vec![Event {
                        kind: "request".into(),
                        title: key.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                Some((&plan, &items)),
            )?;
        }
        feed.objectives[0].status = "cancelled".into();
        for node in &mut feed.nodes {
            node.at = 100;
        }
        feed.nodes.insert(
            3,
            Node {
                objective_id: "second".into(),
                kind: "progress".into(),
                at: 50,
                ..Default::default()
            },
        );
        let mut later = feed.clone();
        later
            .nodes
            .iter_mut()
            .rev()
            .find(|n| !n.task_ids.is_empty())
            .unwrap()
            .at += 1;
        later.merge_legacy_plans();
        assert_eq!(later.objective().unwrap().tasks.len(), 2);
        let mut independent = feed.clone();
        independent.objectives[1].tasks[0].phase += 1;
        independent.merge_legacy_plans();
        assert_eq!(independent.objective().unwrap().tasks.len(), 2);
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("feed.json");
        storage::write_json_secret(&file, &feed)?;
        let original = std::fs::read(&file)?;
        let loaded = read(&file)?;
        assert_eq!(std::fs::read(&file)?, original);
        assert!(loaded.objective().unwrap().tasks.is_empty());
        assert_eq!(loaded.objectives[0].tasks.len(), 2);
        assert_eq!(
            serde_json::to_value(&loaded.nodes)?,
            serde_json::to_value(&feed.nodes)?
        );
        assert_eq!(loaded.nodes.last().unwrap().title, "second");
        Ok(())
    }

    #[test]
    fn explicit_key_adopts_plan_and_worker_history() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut tasks = [build_task("a")?];
        let implicit = Input::default();
        feed.apply(&implicit, Some((&plan, &tasks)))?;
        let worker = feed.nodes[0].id.clone();
        let explicit: Input = serde_json::from_value(serde_json::json!({
            "objective":"release","title":"Release",
            "events":[{"kind":"progress","title":"Started","source":"start","task_ids":["a"]}]
        }))?;
        feed.apply(&explicit, Some((&plan, &tasks)))?;
        let revision = feed.revision;
        feed.apply(&explicit, Some((&plan, &tasks)))?;
        assert_eq!(feed.revision, revision);
        tasks[0].status = "completed".into();
        feed.apply(&implicit, Some((&plan, &tasks)))?;
        assert_eq!(feed.objectives.len(), 1);
        assert_eq!(feed.current, "release");
        assert_eq!(feed.nodes.len(), 2);
        assert!(feed.nodes.iter().all(|n| n.objective_id == "release"));
        assert_eq!(
            feed.nodes.iter().find(|n| n.id == worker).unwrap().status,
            "completed"
        );
        Ok(())
    }

    #[test]
    fn late_delegations_only_update_existing_closed_tasks() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut tasks = [build_task("a")?, build_task("b")?, build_task("c")?];
        feed.apply(
            &Input {
                objective: Some("release".into()),
                status: Some("completed".into()),
                ..Default::default()
            },
            Some((&plan, &tasks[..1])),
        )?;
        tasks[0].status = "completed".into();
        feed.apply(&Input::default(), Some((&plan, &tasks)))?;
        assert_eq!(feed.objective().unwrap().tasks, [Task::from(&tasks[0])]);
        assert_eq!(feed.nodes.len(), 3);
        Ok(())
    }

    #[test]
    fn delivery_excludes_late_local_tasks_without_erasing_history() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut tasks = [build_task("a")?, build_task("b")?];
        for task in &mut tasks {
            task.status = "completed".into();
            task.assigned_to = None;
        }
        feed.apply(
            &Input {
                objective: Some("delivered".into()),
                status: Some("completed".into()),
                ..Default::default()
            },
            Some((&plan, &tasks[..1])),
        )?;
        feed.push(Node {
            kind: "result".into(),
            ..Default::default()
        });
        feed.apply(&Input::default(), Some((&plan, &tasks)))?;
        assert_eq!(feed.objective().unwrap().tasks.len(), 1);
        feed.objectives[0].tasks.push(Task::from(&tasks[1]));
        feed.merge_legacy_plans();
        assert_eq!(feed.objective().unwrap().tasks, [Task::from(&tasks[0])]);
        assert_eq!(feed.nodes.len(), 3);
        Ok(())
    }

    #[test]
    fn closed_plan_drops_only_late_mirrors_owned_by_next_goal() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut tasks = [build_task("a")?, build_task("b")?];
        let done = Input {
            objective: Some("release".into()),
            status: Some("completed".into()),
            ..Default::default()
        };
        feed.apply(&done, Some((&plan, &tasks[..1])))?;
        feed.push(Node {
            kind: "result".into(),
            ..Default::default()
        });
        feed.apply(&done, Some((&plan, &tasks)))?;
        tasks[1].status = "completed".into();
        feed.apply(
            &Input {
                objective: Some("next".into()),
                ..Default::default()
            },
            Some((&plan, &tasks)),
        )?;
        feed.merge_legacy_plans();
        assert_eq!(feed.objectives[0].tasks.len(), 1);
        assert_eq!(feed.objectives[0].tasks[0].id, "a");
        assert_eq!(feed.objectives[1].tasks.len(), 2);
        assert_eq!(
            feed.nodes
                .iter()
                .filter(|n| n.task_ids.iter().any(|id| id == "b"))
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn same_title_does_not_join_distinct_plans_or_explicit_keys() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        for (key, task) in [(None, "a"), (Some("one"), "b"), (Some("two"), "b")] {
            let input = Input {
                objective: key.map(str::to_owned),
                title: Some("Release".into()),
                ..Default::default()
            };
            feed.apply(&input, Some((&plan, &[build_task(task)?])))?;
        }
        feed.merge_legacy_plans();
        assert_eq!(feed.objectives.len(), 3);
        let owners: Vec<_> = feed.nodes.iter().map(|n| n.objective_id.as_str()).collect();
        assert_eq!(owners, ["main", "one", "two"]);
        Ok(())
    }

    #[test]
    fn legacy_read_reconciles_snapshots_without_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.json");
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut tasks = [build_task("a")?, build_task("b")?];
        tasks[1].assigned_to = None;
        for key in ["plan-53", "release"] {
            if key == "release" {
                tasks[0].status = "completed".into();
                feed.current.clear(); // Simulate the old writer appending a fresh snapshot.
            }
            let input = Input {
                objective: Some(key.into()),
                ..Default::default()
            };
            feed.apply(&input, Some((&plan, &tasks)))?;
        }
        assert_eq!(feed.nodes.len(), 4);
        let bytes = serde_json::to_vec(&feed)?;
        std::fs::write(&path, &bytes)?;
        let mut merged = read(&path)?;
        assert_eq!(std::fs::read(&path)?, bytes);
        assert_eq!(merged.revision, feed.revision);
        assert_eq!(merged.objectives.len(), 1);
        assert_eq!(merged.objective().unwrap().tasks[0].status, "completed");
        assert_eq!(merged.nodes.len(), 2);
        assert!(merged.nodes.iter().all(|n| n.objective_id == "release"));
        assert_eq!(merged.nodes[0].id, feed.nodes[1].id);
        assert_eq!(merged.nodes[1].status, "completed");
        merged.apply(&Input::default(), Some((&plan, &tasks)))?;
        assert_eq!(merged.revision, feed.revision);
        Ok(())
    }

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
        let mut feed: Feed = storage::read_json(p)?;
        feed.merge_legacy_plans();
        Ok(feed)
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
fn implicit_id(id: &str) -> bool {
    id == "main"
        || id
            .strip_prefix("plan-")
            .is_some_and(|n| n.parse::<u64>().is_ok())
}

impl Objective {
    fn matches_plan<'a>(&self, ids: impl Iterator<Item = &'a str>) -> bool {
        let expected: std::collections::HashSet<_> =
            self.tasks.iter().map(|t| t.id.as_str()).collect();
        !expected.is_empty()
            && !expected.contains("")
            && expected.len() == self.tasks.len()
            && expected == ids.collect::<std::collections::HashSet<_>>()
    }
}

// Empty activity-only objectives can intervene while the todo store still
// contains the last closed plan. Stop at the first independent plan.
fn stale_plan(before: &[Objective], tasks: &[Task]) -> bool {
    !tasks.is_empty()
        && tasks
            .iter()
            .all(|t| t.status == "completed" && !t.id.is_empty())
        && before
            .iter()
            .rev()
            .find(|o| !o.tasks.is_empty())
            .is_some_and(|o| {
                matches!(o.status.as_str(), "completed" | "cancelled") && o.tasks == tasks
            })
}

impl Feed {
    fn rename_plan(&mut self, from: &str, to: &str) {
        if self.current == from {
            self.current = to.to_owned();
        }
        for node in &mut self.nodes {
            if node.objective_id == from {
                node.objective_id = to.to_owned();
            }
        }
    }

    // Old writers appended a second snapshot when the agent supplied its key.
    // Keep the explicit snapshot and reconcile only the two adjacent histories.
    fn merge_legacy_plans(&mut self) {
        // Older worker mirrors could append new lanes to a closed deployment
        // before the next objective was named. Only retire an unfinished mirror
        // when the following snapshot already owns that exact worker source.
        for i in 1..self.objectives.len() {
            let (before, after) = self.objectives.split_at_mut(i);
            let closed = &mut before[i - 1];
            if closed.status != "completed"
                || closed
                    .tasks
                    .iter()
                    .all(|t| t.owner.is_empty() || t.status == "completed")
            {
                continue;
            }
            let Some(end) = self
                .nodes
                .iter()
                .rev()
                .find(|n| n.objective_id == closed.id && n.kind == "result")
                .map(|n| n.seq)
            else {
                continue;
            };
            let next = &after[0];
            closed.tasks.retain(|task| {
                if task.owner.is_empty()
                    || !matches!(task.status.as_str(), "pending" | "in_progress")
                {
                    return true;
                }
                let source = format!("worker:{}:{}", task.id, task.owner);
                let mirrored = self.nodes.iter().any(|n| {
                    n.objective_id == next.id
                        && n.kind == "delegation"
                        && n.source == source
                        && n.title == task.title
                }) && self.nodes.iter().any(|n| {
                    n.objective_id == closed.id
                        && n.kind == "delegation"
                        && n.seq > end
                        && n.source == source
                }) && !self.nodes.iter().any(|n| {
                    n.objective_id == closed.id
                        && n.task_ids.contains(&task.id)
                        && (n.seq <= end || n.source != source)
                });
                if mirrored {
                    self.nodes
                        .retain(|n| n.objective_id != closed.id || n.source != source);
                }
                !mirrored
            });
        }
        let mut i = 1;
        while i < self.objectives.len() {
            let previous = &self.objectives[i - 1];
            let next = &self.objectives[i];
            if !implicit_id(&previous.id)
                || implicit_id(&next.id)
                || next.id.is_empty()
                || previous.id == self.current
                || previous.status != "in_progress"
                || previous.tasks.len() != next.tasks.len()
                || !previous.matches_plan(next.tasks.iter().map(|t| t.id.as_str()))
            {
                i += 1;
                continue;
            }
            let to = next.id.clone();
            let from = self.objectives.remove(i - 1).id;
            let mut last_tasks = std::collections::HashMap::new();
            let mut sources = std::collections::HashSet::new();
            for n in &self.nodes {
                if n.objective_id == from && n.kind == "task" {
                    last_tasks.insert(
                        n.task_ids.clone(),
                        (n.title.clone(), n.status.clone(), n.detail.clone()),
                    );
                } else if n.objective_id == to && !n.source.is_empty() {
                    sources.insert(n.source.clone());
                }
            }
            self.nodes.retain(|n| {
                if n.objective_id == from {
                    return !sources.contains(&n.source);
                }
                if n.objective_id == to && n.kind == "task" {
                    return last_tasks
                        .remove(&n.task_ids)
                        .is_none_or(|(title, status, detail)| {
                            title != n.title || status != n.status || detail != n.detail
                        });
                }
                true
            });
            self.rename_plan(&from, &to);
            i += 1;
        }
        // A completed result fixes the membership of the delivered plan. Later
        // task mirrors are still available in the raw log. Explicit references
        // and tasks with earlier history always take precedence.
        for obj in &mut self.objectives {
            if obj.status != "completed" || obj.tasks.is_empty() {
                continue;
            }
            let events = self.nodes.iter().filter(|n| n.objective_id == obj.id);
            let Some(end) = events
                .clone()
                .rev()
                .find(|n| n.kind == "result")
                .map(|n| n.seq)
            else {
                continue;
            };
            let mut known = std::collections::HashSet::new();
            let mut late = std::collections::HashSet::new();
            for n in events {
                if n.seq > end && matches!(n.kind.as_str(), "task" | "delegation") {
                    late.extend(n.task_ids.iter());
                } else {
                    known.extend(n.task_ids.iter());
                }
            }
            obj.tasks
                .retain(|t| known.contains(&t.id) || !late.contains(&t.id));
        }
        // A legacy copy generated exactly one completed mirror per task.
        // Keep the entire snapshot if any task has other history or references.
        for i in 1..self.objectives.len() {
            let (before, after) = self.objectives.split_at_mut(i);
            let obj = &mut after[0];
            if implicit_id(&obj.id) || obj.id.is_empty() || !stale_plan(before, &obj.tasks) {
                continue;
            }
            let mut seen = std::collections::HashSet::new();
            let mut timestamps = self
                .nodes
                .iter()
                .filter(|n| {
                    n.objective_id == obj.id
                        && n.task_ids
                            .iter()
                            .any(|id| obj.tasks.iter().any(|t| &t.id == id))
                })
                .map(|n| n.at);
            let Some(batch) = timestamps.next() else {
                continue;
            };
            if timestamps.any(|at| at != batch) {
                continue;
            }
            let mirrors_only = self
                .nodes
                .iter()
                .filter(|n| {
                    n.objective_id == obj.id
                        && n.task_ids
                            .iter()
                            .any(|id| obj.tasks.iter().any(|t| &t.id == id))
                })
                .all(|n| {
                    let [id] = n.task_ids.as_slice() else {
                        return false;
                    };
                    let Some(task) = obj.tasks.iter().find(|t| &t.id == id) else {
                        return false;
                    };
                    seen.insert(id.clone())
                        && n.status == "completed"
                        && n.title == task.title
                        && if task.owner.is_empty() {
                            n.kind == "task" && n.source.is_empty() && n.detail == task.reason
                        } else {
                            n.kind == "delegation"
                                && n.source == format!("worker:{}:{}", id, task.owner)
                        }
                });
            if mirrors_only && seen.len() == obj.tasks.len() {
                obj.tasks.clear();
            }
        }
    }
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
        if switched
            && input.objective.is_some()
            && !implicit_id(&id)
            && !self.objectives.iter().any(|o| o.id == id)
            && let Some((_, items)) = plan
            && let Some(previous) = self.objective()
            && implicit_id(&previous.id)
            && previous.status == "in_progress"
            && previous.tasks.len() == items.len()
            && previous.matches_plan(items.iter().map(|t| t.id.as_str()))
        {
            let from = previous.id.clone();
            self.rename_plan(&from, &id);
            self.objectives
                .iter_mut()
                .find(|o| o.id == from)
                .unwrap()
                .id = id.clone();
        }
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
            let mut tasks: Vec<_> = items.iter().map(Task::from).collect();
            if obj.tasks.is_empty()
                && !implicit_id(&obj.id)
                && input.events.iter().all(|e| e.task_ids.is_empty())
            {
                let index = self
                    .objectives
                    .iter()
                    .position(|o| o.id == obj.id)
                    .unwrap_or(self.objectives.len());
                if stale_plan(&self.objectives[..index], &tasks) {
                    tasks.clear();
                }
            }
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
            // A late worker notification still belongs in the event log, but
            // cannot expand a completed delivery's task list.
            if input.objective.is_none()
                && obj.status == "completed"
                && old.as_ref().is_some_and(|o| o.status == "completed")
            {
                tasks.retain(|task| {
                    obj.tasks.iter().any(|t| t.id == task.id)
                        || input.events.iter().any(|e| {
                            e.task_ids
                                .iter()
                                .any(|key| key == &task.id || key == &task.title)
                        })
                });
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
    if load(session)?
        .objective()
        .is_some_and(|o| matches!(o.status.as_str(), "completed" | "cancelled"))
    {
        return Ok(());
    }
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
