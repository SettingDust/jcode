//! Public session activity. Clients read immutable snapshots, never tool transcripts.
mod legacy;
pub(crate) mod progress;
mod projection;
use crate::{
    storage,
    todo::{TodoItem, TodoPlan},
};
use anyhow::{Result, ensure};
pub use projection::Row;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Feed {
    #[serde(default)]
    pub format_version: u8,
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

pub fn needs_confirmation(status: &str) -> bool {
    matches!(status, "needs_user" | "needs_review")
}

impl Objective {
    pub fn todo_attention(&self) -> bool {
        needs_confirmation(&self.status) || self.tasks.iter().any(|t| needs_confirmation(&t.status))
    }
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
/// Facts asserted together for one published result. Missing facts remain unknown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub scope: String,
    #[serde(default)]
    pub committed: bool,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub deployment: Option<Deployment>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deployment {
    NotDeployed,
    Deployed,
    RolledBack,
}
impl Delivery {
    pub fn label(&self) -> String {
        let (scope, status) = self.label_parts();
        match status {
            Some(status) => format!("{scope} · {status}"),
            None => scope,
        }
    }
    pub fn label_parts(&self) -> (String, Option<&'static str>) {
        let mut parts = vec![self.scope.as_str()];
        if self.committed {
            parts.push("已提交");
        }
        if self.verified {
            parts.push("验证通过");
        }
        let deployment = self.deployment.as_ref().map(|status| match status {
            Deployment::NotDeployed => "尚未部署",
            Deployment::Deployed => "已部署",
            Deployment::RolledBack => "已回滚",
        });
        (parts.join(" · "), deployment)
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Node>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    pub objective: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub events: Vec<Event>,
}
#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    #[default]
    Auto,
    Create,
    Update,
    Evidence,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Event {
    pub change: Change,
    pub status: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub metric: String,
    pub verification: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    pub evidence: String,
    pub task_ids: Vec<String>,
    pub source: String,
    #[serde(default)]
    pub work_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_summary_contract() {
        use serde_json::{Value, json};
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../scripts/herdr-app/todo-contract.scenarios.json"
        ))
        .unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let goal = Objective {
                id: case["goal"].as_str().unwrap().into(),
                status: case["goalStatus"].as_str().unwrap_or_default().into(),
                tasks: case["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| Task {
                        id: t["id"].as_str().unwrap().into(),
                        status: t["status"].as_str().unwrap().into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            let feed = Feed {
                nodes: case["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| Node {
                        objective_id: n["goal"].as_str().unwrap().into(),
                        kind: n["kind"].as_str().unwrap().into(),
                        status: n["status"].as_str().unwrap().into(),
                        task_ids: serde_json::from_value(n["taskIds"].clone()).unwrap(),
                        at: n["at"].as_i64().unwrap(),
                        seq: n["seq"].as_u64().unwrap(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            assert_eq!(
                json!(feed.todo_summary(&goal)),
                case["expected"]["summary"],
                "{}",
                case["name"]
            );
            assert_eq!(
                json!(goal.todo_attention()),
                case["expected"]["attention"],
                "{}",
                case["name"]
            );
        }
    }

    fn build_task(id: &str) -> Result<TodoItem> {
        Ok(serde_json::from_value(serde_json::json!({
            "id":id,"content":"Build","priority":"high","status":"in_progress",
            "assigned_to":"worker"
        }))?)
    }

    #[test]
    fn outcome_reminder_respects_explicit_and_inherited_links() -> Result<()> {
        let mut task = build_task("a")?;
        let mut initial = Feed::default();
        let plan = TodoPlan::default();
        task.assigned_to = None;
        initial.apply(&Input::default(), Some((&plan, &[task.clone()])))?;
        let before = initial.revision;
        let previous = [task.clone()];
        task.status = "completed".into();
        let tasks = [task];
        let mut input = Input {
            events: vec![Event {
                kind: "verification".into(),
                work_id: "release".into(),
                title: "Tests passed".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let edit = |feed: &mut Feed, input: &Input| {
            feed.apply_from(input, Some((&plan, &tasks)), Origin::Edit(&previous))
        };
        let mut missing = initial.clone();
        edit(&mut missing, &input)?;
        assert!(missing.link_reminder(before).is_some());
        assert!(missing.nodes.last().unwrap().task_ids.is_empty());
        let revision = missing.revision;
        edit(&mut missing, &input)?;
        assert_eq!(missing.revision, revision);
        assert!(missing.link_reminder(revision).is_none());
        input.events[0].task_ids = vec!["Build".into()];
        edit(&mut initial, &input)?;
        assert!(initial.link_reminder(before).is_none());
        input.events[0].task_ids.clear();
        input.events[0].kind = "result".into();
        initial.apply(&input, None)?;
        assert_eq!(initial.nodes.last().unwrap().task_ids, ["a"]);
        assert!(initial.link_reminder(before).is_none());
        Ok(())
    }

    #[test]
    fn evidence_preserves_report_and_rejects_missing_work() -> Result<()> {
        let mut feed = Feed::default();
        let event = |change, evidence: &str| Input {
            events: vec![Event {
                work_id: "a".into(),
                change,
                kind: "result".into(),
                title: if evidence.is_empty() {
                    "built"
                } else {
                    "screenshot"
                }
                .into(),
                evidence: evidence.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(feed.apply(&event(Change::Evidence, "log"), None).is_err());
        feed.apply(&event(Change::Create, ""), None)?;
        let key = feed.nodes[0].source_key();
        feed.apply(&event(Change::Evidence, "log"), None)?;
        assert_eq!(feed.nodes[0].title, "built");
        assert_eq!(feed.nodes[0].evidence, "log");
        assert_eq!(feed.source(&key).unwrap().evidence, "");
        let rev = feed.revision;
        feed.apply(&event(Change::Evidence, "log"), None)?;
        assert_eq!(feed.revision, rev);
        assert!(feed.apply(&event(Change::Create, "other"), None).is_err());
        Ok(())
    }
    #[test]
    fn evidence_adds_scoped_links_without_rewriting_report_source() -> Result<()> {
        let mut feed = Feed::default();
        let tasks = [build_task("a")?, build_task("b")?];
        let mut input = Input {
            events: vec![Event {
                kind: "result".into(),
                work_id: "release".into(),
                title: "Release".into(),
                task_ids: vec!["a".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        feed.apply(&input, Some((&TodoPlan::default(), &tasks)))?;
        let key = feed.nodes.last().unwrap().source_key();
        let event = &mut input.events[0];
        event.change = Change::Evidence;
        event.evidence = "log".into();
        event.task_ids = vec!["b".into()];
        feed.apply(&input, None)?;
        let revision = feed.revision;
        feed.apply(&input, None)?;
        assert_eq!(feed.revision, revision);
        assert_eq!(feed.nodes.last().unwrap().task_ids, ["a", "b"]);
        assert_eq!(feed.source(&key).unwrap().task_ids, ["a"]);
        assert_eq!(feed.projection()[0].labels, ["01", "02"]);
        Ok(())
    }

    #[test]
    fn work_retry_and_recovery() {
        let mut feed = Feed::default();
        let failure = Node {
            work_id: "tests".into(),
            status: "failed".into(),
            title: "失败".into(),
            ..Default::default()
        };
        feed.push(failure.clone());
        feed.push(failure.clone());
        assert_eq!(feed.revision, 1);
        feed.push(Node {
            evidence: "build.log".into(),
            ..failure.clone()
        });
        assert_eq!(feed.nodes[0].seq, 1);
        assert_eq!(feed.revision, 2);
        feed.push(Node {
            status: "completed".into(),
            title: "通过".into(),
            ..failure.clone()
        });
        assert_eq!(feed.nodes.len(), 1);
        assert_eq!(feed.nodes[0].history.last().unwrap().evidence, "build.log");
        feed.current = "other".into();
        feed.push(failure);
        assert_eq!(feed.nodes.len(), 2);
    }
    #[test]
    fn delivery_belongs_to_one_result_revision() -> Result<()> {
        let mut feed = Feed::default();
        let mut input: Input = serde_json::from_value(
            serde_json::json!({"objective":"release","events":[{"work_id":"build","title":"时间线可分开查看工作和摘要，尚未上线","kind":"result","verification":"179 项定向测试通过","delivery":{"scope":"v1","committed":true,"verified":true}}]}),
        )?;
        feed.apply(&input, None)?;
        assert_eq!(feed.projection()[0].delivery, input.events[0].delivery);
        let key = feed.nodes[0].source_key();
        let id = feed.nodes[0].id.clone();
        input.events[0].change = Change::Update;
        input.events[0].title = "时间线已在本机生效，摘要可从底栏查看".into();
        input.events[0].verification = "四个入口与共享服务版本一致".into();
        input.events[0].delivery.as_mut().unwrap().deployment = Some(Deployment::Deployed);
        feed.apply(&input, None)?;
        assert!(feed.nodes[0].description().contains("已部署"));
        assert_eq!(feed.nodes.len(), 1);
        assert_eq!(feed.nodes[0].id, id);
        let previous = feed.source(&key).unwrap();
        assert_eq!(previous.verification, "179 项定向测试通过");
        assert!(!previous.description().contains("已部署"));
        input.events[0].delivery = None;
        input.events[0].change = Change::Evidence;
        input.events[0].evidence = "验收记录".into();
        feed.apply(&input, None)?;
        assert!(feed.nodes[0].description().contains("已部署"));
        input.events[0].change = Change::Update;
        input.events[0].title = "新版本".into();
        feed.apply(&input, None)?;
        assert!(feed.projection()[0].delivery.is_none());
        Ok(())
    }
    #[test]
    fn work_id_updates_one_result_and_keeps_task_links() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let items = [build_task("a")?];
        feed.apply(
            &Input {
                objective: Some("goal".into()),
                events: vec![Event {
                    kind: "progress".into(),
                    title: "定位问题".into(),
                    work_id: "work-1".into(),
                    task_ids: vec!["a".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
            Some((&plan, &items)),
        )?;
        let id = feed
            .nodes
            .iter()
            .find(|node| node.work_id == "work-1")
            .unwrap()
            .id
            .clone();
        feed.apply(
            &Input {
                objective: Some("goal".into()),
                events: vec![Event {
                    kind: "result".into(),
                    title: "问题已修复".into(),
                    work_id: "work-1".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            Some((&plan, &items)),
        )?;
        assert_eq!(
            feed.nodes
                .iter()
                .filter(|node| node.work_id == "work-1")
                .count(),
            1
        );
        let node = feed.nodes.iter().find(|node| node.id == id).unwrap();
        assert_eq!(node.title, "问题已修复");
        assert_eq!(node.task_ids, ["a"]);
        assert_eq!(node.work_id, "work-1");
        Ok(())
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
    fn cumulative_replay_keeps_changes_additions_and_references() -> Result<()> {
        let tasks: Vec<_> = (1..=46)
            .map(|i| Task {
                id: format!("t{i}"),
                title: format!("Task {i}"),
                status: "completed".into(),
                ..Default::default()
            })
            .collect();
        let mut previous = tasks[..40].to_vec();
        for task in &mut previous[38..] {
            task.status = "pending".into();
        }
        let feed = Feed {
            current: "next".into(),
            objectives: vec![
                Objective {
                    id: "old".into(),
                    status: "completed".into(),
                    tasks: previous,
                    ..Default::default()
                },
                Objective {
                    id: "next".into(),
                    tasks: tasks.clone(),
                    ..Default::default()
                },
            ],
            nodes: tasks
                .iter()
                .enumerate()
                .map(|(i, t)| Node {
                    objective_id: "next".into(),
                    at: if i < 39 { 100 } else { 200 },
                    kind: "task".into(),
                    task_ids: vec![t.id.clone()],
                    title: t.title.clone(),
                    status: t.status.clone(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut split = feed.clone();
        split.nodes[37].at += 1;
        split.hide_replayed_prefixes();
        assert_eq!(split.objective().unwrap().tasks, tasks);
        let mut independent = feed.clone();
        independent.objectives[0].tasks[39].id = "other".into();
        independent.hide_replayed_prefixes();
        assert_eq!(independent.objective().unwrap().tasks, tasks);
        let mut linked = feed.clone();
        linked.nodes.push(Node {
            objective_id: "next".into(),
            kind: "verification".into(),
            task_ids: vec![tasks[4].id.clone()],
            ..Default::default()
        });
        linked.hide_replayed_prefixes();
        assert_eq!(
            linked.objective().unwrap().tasks,
            [&tasks[4..5], &tasks[38..]].concat()
        );
        let mut projected = feed.clone();
        projected.hide_replayed_prefixes();
        assert_eq!(projected.objective().unwrap().tasks, tasks[38..]);
        assert_eq!(
            serde_json::to_value(projected.nodes)?,
            serde_json::to_value(feed.nodes)?
        );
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
    fn closed_plan_replay_only_records_real_transitions() -> Result<()> {
        for status in ["completed", "cancelled"] {
            let mut feed = Feed::default();
            let plan = TodoPlan::default();
            let mut tasks = [build_task("a")?, build_task("b")?];
            for task in &mut tasks {
                task.assigned_to = None;
                task.status = "completed".into();
            }
            feed.apply(
                &Input {
                    status: Some(status.into()),
                    ..Default::default()
                },
                Some((&plan, &tasks[..1])),
            )?;
            feed.apply(&Input::default(), Some((&plan, &tasks)))?;
            let revision = feed.revision;
            feed.apply(&Input::default(), Some((&plan, &tasks)))?;
            assert_eq!(feed.revision, revision, "{status}");
            assert_eq!(feed.objective().unwrap().tasks.len(), 1);
            for state in ["in_progress", "failed", "in_progress", "completed"] {
                tasks[1].status = state.into();
                feed.apply(&Input::default(), Some((&plan, &tasks)))?;
                assert_eq!(feed.nodes.last().unwrap().status, state);
            }
            assert_eq!(feed.revision, revision + 4);
        }
        Ok(())
    }

    #[test]
    fn cumulative_edit_starts_one_follow_up_and_keeps_it_scoped() -> Result<()> {
        let mut feed = Feed::default();
        let plan = TodoPlan::default();
        let mut items = [build_task("old")?, build_task("late")?, build_task("new")?];
        for task in &mut items[..2] {
            task.status = "completed".into();
            task.assigned_to = None;
        }
        feed.apply(
            &Input {
                objective: Some("release".into()),
                status: Some("completed".into()),
                ..Default::default()
            },
            Some((&plan, &items[..1])),
        )?;
        let closed = feed.objectives[0].clone();
        let input = Input::default();
        feed.apply_from(&input, Some((&plan, &items)), Origin::Edit(&items[..2]))?;
        let revision = feed.revision;
        assert_eq!(feed.objectives.len(), 2);
        assert_eq!(feed.objective().unwrap().tasks, [Task::from(&items[2])]);
        feed.apply_from(&input, Some((&plan, &items)), Origin::Edit(&items))?;
        feed.apply_from(&input, Some((&plan, &items)), Origin::Worker)?;
        assert_eq!(feed.revision, revision);
        items[2].status = "completed".into();
        feed.apply_from(&input, Some((&plan, &items)), Origin::Worker)?;
        assert_eq!(feed.objectives[0], closed);
        assert_eq!(feed.objective().unwrap().tasks, [Task::from(&items[2])]);
        assert_eq!(feed.nodes.len(), 2);
        let named = Input {
            objective: Some("follow-up".into()),
            ..Default::default()
        };
        feed.apply_from(&named, Some((&plan, &items)), Origin::Edit(&items))?;
        assert_eq!(feed.current, "follow-up");
        assert_eq!(feed.objectives.len(), 2);
        assert_eq!(feed.objective().unwrap().tasks, [Task::from(&items[2])]);
        Ok(())
    }

    #[test]
    fn closed_session_sync_does_not_republish_unscoped_tasks() -> Result<()> {
        let plan = TodoPlan::default();
        let mut items = (0..85)
            .map(|i| build_task(&format!("t{i}")))
            .collect::<Result<Vec<_>>>()?;
        for task in &mut items {
            task.assigned_to = None;
            task.status = "completed".into();
        }
        let mut feed = Feed::default();
        feed.apply(
            &Input {
                status: Some("completed".into()),
                ..Default::default()
            },
            Some((&plan, &items[..42])),
        )?;
        let revision = feed.revision;
        let activity = Input {
            events: vec![Event {
                kind: "result".into(),
                title: "Release".into(),
                work_id: "release".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for _ in 0..2 {
            feed.apply_from(&activity, Some((&plan, &items)), Origin::Edit(&items))?;
            feed.apply_from(
                &Input::default(),
                Some((&plan, &items[42..])),
                Origin::Worker,
            )?;
        }
        assert_eq!(feed.revision, revision + 1);
        assert_eq!(feed.objectives.len(), 1);
        assert_eq!(feed.objective().unwrap().tasks.len(), 42);
        assert_eq!(feed.nodes.len(), 43);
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
    fn verified_delivery_keeps_unstarted_follow_up_without_inventing_nodes() {
        let mut feed = Feed {
            current: "readme".into(),
            ..Default::default()
        };
        let tasks: Vec<_> = [
            "completed",
            "completed",
            "pending",
            "pending",
            "in_progress",
            "pending",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, status)| Task {
            id: (i + 1).to_string(),
            status: status.into(),
            ..Default::default()
        })
        .collect();
        feed.objectives.push(Objective {
            id: feed.current.clone(),
            status: "completed".into(),
            tasks: tasks.clone(),
            ..Default::default()
        });
        for (at, kind, id) in [
            (1, "task", 1),
            (2, "task", 2),
            (2, "verification", 0),
            (3, "delegation", 3),
            (3, "delegation", 4),
            (4, "task", 5),
        ] {
            feed.push(Node {
                kind: kind.into(),
                task_ids: if id == 0 {
                    vec![]
                } else {
                    vec![id.to_string()]
                },
                status: if id == 0 {
                    String::new()
                } else {
                    tasks[id - 1].status.clone()
                },
                ..Default::default()
            });
            feed.nodes.last_mut().unwrap().at = at;
        }
        let mut different_batch = feed.clone();
        different_batch.nodes[2].at = 3;
        different_batch.project_follow_ups();
        assert_eq!(different_batch.objectives, feed.objectives);
        let mut referenced = feed.clone();
        referenced.nodes[2].task_ids.push("4".into());
        referenced.project_follow_ups();
        assert_eq!(referenced.objectives[0].tasks.last(), Some(&tasks[3]));
        assert_eq!(referenced.nodes[4].objective_id, "readme");
        feed.project_follow_ups();
        assert_eq!(feed.objective().unwrap().tasks, tasks[..2]);
        assert_eq!(feed.objectives[1].tasks, tasks[2..]);
        assert_eq!(feed.nodes.len(), 6);
        assert!(
            feed.nodes[3..]
                .iter()
                .all(|n| n.objective_id == feed.objectives[1].id)
        );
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
        feed.project_follow_ups();
        assert_eq!(feed.objectives[1].tasks, [Task::from(&tasks[1])]);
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
        let delivery = self
            .delivery
            .as_ref()
            .map(Delivery::label)
            .unwrap_or_default();
        [
            &delivery,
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
// Keep selection receipts private to storage, outside the client projection.
#[derive(Default, Serialize, Deserialize)]
struct StoredFeed {
    #[serde(flatten)]
    feed: Feed,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    reviewed: std::collections::BTreeSet<String>,
}
fn read_stored(p: &Path) -> Result<StoredFeed> {
    if p.try_exists()? {
        let mut stored: StoredFeed = storage::read_json(p)?;
        if stored.feed.format_version == 0 {
            stored.feed.merge_legacy_plans();
        }
        Ok(stored)
    } else {
        Ok(StoredFeed {
            feed: Feed {
                format_version: 1,
                ..Default::default()
            },
            ..Default::default()
        })
    }
}
fn read(p: &Path) -> Result<Feed> {
    Ok(read_stored(p)?.feed)
}
pub fn load(session: &str) -> Result<Feed> {
    let mut feed = read(&path(session)?)?;
    if feed.format_version == 0 {
        feed.hide_replayed_prefixes();
        feed.project_follow_ups();
    }
    fn sanitize(node: &mut Node) {
        if node.kind == "delegation" && node.detail.starts_with("session_") {
            node.detail = owner_label(&node.detail).to_owned();
        }
    }
    for node in &mut feed.nodes {
        sanitize(node);
        node.history.iter_mut().for_each(sanitize);
    }
    Ok(feed)
}
fn implicit_id(id: &str) -> bool {
    id == "main"
        || id
            .strip_prefix("plan-")
            .is_some_and(|n| n.parse::<u64>().is_ok())
}

#[derive(Clone, Copy)]
enum Origin<'a> {
    Snapshot,
    Edit(&'a [TodoItem]),
    Worker,
}

impl Objective {
    fn closed(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "cancelled")
    }

    fn owns(&self, id: &str) -> bool {
        self.tasks.iter().any(|task| task.id == id)
    }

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

    /// Ordered IDs for the compact plan. Work results alone cannot date task completion.
    pub fn todo_summary<'a>(&self, goal: &'a Objective) -> Vec<&'a str> {
        let review = goal.tasks.iter().find(|t| needs_confirmation(&t.status));
        let current = goal
            .tasks
            .iter()
            .find(|t| t.status == "in_progress")
            .or_else(|| {
                goal.tasks
                    .iter()
                    .find(|t| matches!(t.status.as_str(), "blocked" | "waiting"))
            });
        let done: std::collections::HashMap<_, _> = goal
            .tasks
            .iter()
            .filter(|t| t.status == "completed")
            .map(|t| (t.id.as_str(), t))
            .collect();
        let latest = self
            .displayed_nodes()
            .filter(|n| {
                n.objective_id == goal.id
                    && n.status == "completed"
                    && matches!(n.kind.as_str(), "task" | "delegation")
            })
            .filter_map(|n| {
                let [id] = n.task_ids.as_slice() else {
                    return None;
                };
                Some(((n.at, n.seq), *done.get(id.as_str())?))
            })
            .max_by_key(|(stamp, _)| *stamp)
            .map(|(_, t)| t);
        let next = goal.tasks.iter().find(|t| t.status == "pending");
        let mut ids = Vec::with_capacity(3);
        let ordered = if review.is_some() {
            [review, current, next, latest]
        } else {
            [current, latest, next, None]
        };
        for task in ordered.into_iter().flatten() {
            if !task.id.is_empty() && !ids.contains(&task.id.as_str()) {
                ids.push(task.id.as_str());
            }
            if ids.len() == 3 {
                break;
            }
        }
        ids
    }

    pub fn objective(&self) -> Option<&Objective> {
        self.objectives.iter().find(|o| o.id == self.current)
    }
    fn push(&mut self, node: Node) {
        self.write_node(node, Change::Auto)
            .expect("automatic event has no identity preconditions");
    }
    fn write_node(&mut self, node: Node, change: Change) -> Result<()> {
        self.write_node_at(node, change, chrono::Utc::now().timestamp())
    }
    fn write_node_at(&mut self, mut node: Node, change: Change, published: i64) -> Result<()> {
        node.objective_id = self.current.clone();
        if let Some(index) = self.nodes.iter().position(|n| {
            n.objective_id == self.current
                && n.work_id == node.work_id
                && (!node.work_id.is_empty()
                    || (!node.source.is_empty() && n.source == node.source))
        }) {
            let old = &mut self.nodes[index];
            if change == Change::Evidence {
                ensure!(
                    !node.detail.is_empty() || !node.evidence.is_empty(),
                    "evidence requires a detail or reference"
                );
                node.title.clone_from(&old.title);
                node.kind.clone_from(&old.kind);
                node.status.clone_from(&old.status);
                node.metric.clone_from(&old.metric);
                node.verification.clone_from(&old.verification);
                node.delivery.clone_from(&old.delivery);
                // Evidence can supply an explicit missing link but cannot
                // remove an existing association or change a past source.
                let extra = std::mem::take(&mut node.task_ids);
                node.task_ids.clone_from(&old.task_ids);
                for id in extra {
                    if !node.task_ids.contains(&id) {
                        node.task_ids.push(id);
                    }
                }
                node.source.clone_from(&old.source);
            }
            node.id.clone_from(&old.id);
            node.at = old.at;
            node.seq = old.seq;
            if node.task_ids.is_empty() {
                node.task_ids.clone_from(&old.task_ids);
            }
            if node.status.is_empty() && node.kind == old.kind {
                node.status.clone_from(&old.status);
            }
            if node.source.is_empty() {
                node.source.clone_from(&old.source);
            }
            if (
                node.kind.as_str(),
                &node.title,
                &node.status,
                &node.metric,
                &node.verification,
                &node.delivery,
            ) == (
                old.kind.as_str(),
                &old.title,
                &old.status,
                &old.metric,
                &old.verification,
                &old.delivery,
            ) {
                // Detail-only edits invalidate snapshots, not the report cursor or reading order.
                if node.detail.is_empty() {
                    node.detail.clone_from(&old.detail);
                }
                if node.evidence.is_empty() {
                    node.evidence.clone_from(&old.evidence);
                }
                if node.detail == old.detail
                    && node.evidence == old.evidence
                    && node.source == old.source
                    && node.task_ids == old.task_ids
                {
                    return Ok(());
                }
                ensure!(change != Change::Create, "work already exists");
                self.revision += 1;
                node.history = std::mem::take(&mut old.history);
                // Keep the evidence available when this conclusion was first published.
                if node.history.last().is_none_or(|h| h.seq != old.seq) {
                    node.history.push(std::mem::take(old));
                }
                *old = node;
                return Ok(());
            }
            ensure!(change != Change::Create, "work already exists");
            let mut previous = self.nodes.remove(index);
            node.history = std::mem::take(&mut previous.history);
            node.history.push(previous);
        } else {
            ensure!(
                !matches!(change, Change::Update | Change::Evidence),
                "unknown work"
            );
        }
        self.revision += 1;
        node.seq = self.revision;
        node.at = published;
        if node.id.is_empty() {
            node.id = format!("n{}", self.revision)
        }
        self.nodes.push(node);
        Ok(())
    }
    fn apply(&mut self, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
        self.apply_from(input, plan, Origin::Snapshot)
    }

    fn apply_from(
        &mut self,
        input: &Input,
        plan: Option<(&TodoPlan, &[TodoItem])>,
        origin: Origin<'_>,
    ) -> Result<()> {
        let default_title =
            plan.and_then(|(p, _)| p.title.as_deref().or(p.user_intention.as_deref()));
        let mut id = input
            .objective
            .clone()
            .unwrap_or_else(|| self.current.clone());
        let mut tasks = plan.map(|(_, items)| items.iter().map(Task::from).collect::<Vec<_>>());
        let referenced = |task: &Task| {
            input
                .events
                .iter()
                .flat_map(|event| &event.task_ids)
                .any(|key| key == &task.id || key == &task.title)
        };
        // The Todo store is session-wide. Only a user-facing plan edit can
        // start another objective from a cumulative list, never a worker echo.
        if let Some(previous) = self.objective()
            && let Some(items) = &mut tasks
        {
            let added = |task: &Task| {
                !task.id.is_empty()
                    && matches!(origin, Origin::Edit(before) if !before.iter().any(|old| old.id == task.id))
            };
            let replace = input.objective.is_none()
                && previous.closed()
                && match origin {
                    Origin::Snapshot => {
                        !items.is_empty() && items.iter().all(|task| !previous.owns(&task.id))
                    }
                    Origin::Edit(_) => items
                        .iter()
                        .any(|task| added(task) && !previous.owns(&task.id)),
                    Origin::Worker => false,
                };
            if replace {
                id = format!("plan-{}", self.revision + 1);
            }
            if !matches!(origin, Origin::Snapshot) {
                let target = self.objectives.iter().find(|goal| goal.id == id);
                let adopting = target.is_none()
                    && implicit_id(&previous.id)
                    && previous.status == "in_progress"
                    && !implicit_id(&id);
                items.retain(|task| {
                    added(task)
                        || referenced(task)
                        || target.is_some_and(|goal| goal.owns(&task.id))
                        || (adopting && previous.owns(&task.id))
                });
            }
        }
        if id.is_empty() {
            id = "main".into()
        }
        let switched = id != self.current;
        if switched
            && input.objective.is_some()
            && !implicit_id(&id)
            && !self.objectives.iter().any(|o| o.id == id)
            && let Some(items) = &tasks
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
            && !obj.closed()
            && let Some(title) = default_title
        {
            obj.title = public(title)
        }
        if let Some(status) = &input.status {
            obj.status = status.clone()
        }
        if let Some(mut tasks) = tasks {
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
            // A closed delivery keeps its task list. Snapshot-only late events
            // have no task row to compare against, so use the latest transition.
            let closed = input.objective.is_none()
                && obj.closed()
                && old.as_ref().is_some_and(Objective::closed);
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
                if closed
                    && prev.is_none()
                    && self
                        .nodes
                        .iter()
                        .rev()
                        .find(|n| {
                            n.objective_id == obj.id
                                && matches!(n.kind.as_str(), "task" | "delegation")
                                && n.task_ids.as_slice() == [task.id.as_str()]
                        })
                        .is_some_and(|n| {
                            n.title == node.title
                                && n.status == node.status
                                && n.detail == node.detail
                                && n.source == node.source
                        })
                {
                    continue;
                }
                self.push(node);
            }
            if closed || (matches!(origin, Origin::Worker) && old.is_some()) {
                for task in tasks {
                    if let Some(existing) = obj.tasks.iter_mut().find(|t| t.id == task.id) {
                        *existing = task;
                    } else if referenced(&task) {
                        obj.tasks.push(task);
                    }
                }
            } else {
                obj.tasks = tasks;
            }
        }
        if switched || old.as_ref() != Some(&obj) {
            self.revision += 1;
        }
        for event in &input.events {
            ensure!(
                !event.title.trim().is_empty(),
                "activity event requires a public title"
            );
            let mut delivery = event.delivery.clone();
            if let Some(d) = &mut delivery {
                d.scope = public(&d.scope);
                ensure!(
                    event.kind == "result"
                        && event.change != Change::Evidence
                        && !d.scope.is_empty()
                        && (d.verified || d.committed || d.deployment.is_some()),
                    "delivery requires a scoped result and an explicit fact"
                );
            }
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
                if !ids.contains(&matches[0].id) {
                    ids.push(matches[0].id.clone());
                }
            }
            let source = if event.source.is_empty() {
                String::new()
            } else {
                format!("agent:{}", event.source)
            };
            ensure!(
                event.change == Change::Auto || !event.work_id.trim().is_empty(),
                "explicit change requires work_id"
            );
            self.write_node(
                Node {
                    kind: event.kind.clone(),
                    title: public(&event.title),
                    detail: public(&event.detail),
                    metric: public(&event.metric),
                    verification: public(&event.verification),
                    delivery,
                    evidence: public(&event.evidence),
                    source,
                    work_id: public(&event.work_id),
                    status: event.status.clone(),
                    task_ids: ids,
                    ..Default::default()
                },
                event.change,
            )?;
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
"description":"Publish public outcomes and decisions. Task updates do not link events automatically. Set task_ids on each task-specific result or verification. Keep the objective and work_id for the same deliverable through implementation, verification and deployment, even across turns. Skip routine steps, private reasoning and worker internals.",
"properties":{"objective":{"type":"string","minLength":1},"title":{"type":"string","minLength":1},"status":{"type":"string","enum":["in_progress","completed","needs_review","blocked","cancelled"]},
"events":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["kind","title"],"properties":{
"change":{"type":"string","enum":["create","update","evidence"],"description":"Use work_id. Create once, update a conclusion, or add detail/evidence without moving the work. Omit for automatic upsert."},
"status":{"type":"string","enum":["in_progress","blocked","failed","needs_review","completed","cancelled"]},
"kind":{"type":"string","enum":["request","discovery","decision","plan","progress","verification","result"]},"title":{"type":"string","minLength":1,"description":"Lead with the subject and user-visible outcome in one short, standalone clause. Aim for 16 Chinese characters or 6 words. Keep failures and rollout limits explicit. Put supporting context in detail, test counts and commit IDs in verification or evidence. Do not copy worker instructions into titles."},"detail":{"type":"string","description":"Explain impact, a key trade-off or a remaining limitation without repeating the title. Say what the user needs to decide only when action is required."},
"metric":{"type":"string","description":"Observed result with units, e.g. 38 px → 10 px. Omit if unknown."},
"verification":{"type":"string","description":"Checks performed, outcomes and remaining limits"},
"delivery":{"type":"object","additionalProperties":false,"required":["scope"],"description":"For result only. Supply the complete set of confirmed facts for a single artifact or version on each update. Omit unknown deployment.","properties":{"scope":{"type":"string","minLength":1},"committed":{"type":"boolean"},"verified":{"type":"boolean"},"deployment":{"type":"string","enum":["not_deployed","deployed","rolled_back"]}}},
"evidence":{"type":"string","description":"Public evidence reference, e.g. artifact name or commit"},"source":{"type":"string","description":"Stable source key for retries"},"work_id":{"type":"string","description":"Choose a stable key for the deliverable, e.g. timeline-reading. Reuse it when the conclusion changes. For a standalone verification use e.g. check:layout::minutes to link later public verdicts for `layout::minutes`. Give independent deliverables distinct keys. Do not derive it from a stage, timestamp or commit."},"task_ids":{"type":"array","items":{"type":"string"},"description":"Use task IDs or exact unique names, e.g. [\"Run tests\"]. Include only tasks this event covers. Omit for goal-wide or uncertain scope. Omission keeps existing links. Updates replace supplied links, evidence adds them."}}}}}})
}
pub(crate) fn validate_edit(
    session: &str,
    input: &Input,
    plan: &TodoPlan,
    previous: &[TodoItem],
    items: &[TodoItem],
) -> Result<Option<String>> {
    let mut feed = read(&path(session)?)?;
    let before = feed.revision;
    feed.apply_from(input, Some((plan, items)), Origin::Edit(previous))?;
    Ok(feed.link_reminder(before))
}

impl Feed {
    // Inspect the validated edit so inherited links and retries need no reminder.
    fn link_reminder(&self, before: u64) -> Option<String> {
        let mut added = self.nodes.iter().rev().take_while(|n| n.seq > before);
        let missing = added
            .clone()
            .any(|n| matches!(n.kind.as_str(), "verification" | "result") && n.task_ids.is_empty());
        if !missing {
            return None;
        }
        added.find(|n| n.kind == "task" && n.status == "completed")?;
        Some("An outcome has no task link. For task-specific work, include exact task names in task_ids on the same work_id. Leave goal-wide outcomes unlinked.".into())
    }
}

pub(crate) fn record_edit(
    session: &str,
    input: &Input,
    plan: &TodoPlan,
    previous: &[TodoItem],
    items: &[TodoItem],
) -> Result<()> {
    publish_plan(session, input, plan, items, Origin::Edit(previous))
}

pub(crate) fn record_workers(session: &str, items: &[TodoItem]) -> Result<()> {
    publish_plan(
        session,
        &Input::default(),
        &TodoPlan::default(),
        items,
        Origin::Worker,
    )?;
    crate::beads::workers_changed(session);
    Ok(())
}

fn publish_plan(
    session: &str,
    input: &Input,
    plan: &TodoPlan,
    items: &[TodoItem],
    origin: Origin<'_>,
) -> Result<()> {
    if mutate_stored(&path(session)?, |stored| {
        stored.feed.apply_from(input, Some((plan, items)), origin)
    })? {
        crate::timeline_reports::schedule(session);
    }
    Ok(())
}
fn update(p: &Path, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
    mutate_stored(p, |stored| stored.feed.apply(input, plan)).map(|_| ())
}
fn mutate_stored(p: &Path, apply: impl FnOnce(&mut StoredFeed) -> Result<()>) -> Result<bool> {
    storage::ensure_dir(p.parent().unwrap())?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p.with_extension("lock"))?;
    guard.lock()?;
    let mut stored = read_stored(p)?;
    let old = stored.feed.revision;
    let reviewed = stored.reviewed.len();
    apply(&mut stored)?;
    let changed = stored.feed.revision != old;
    if changed || reviewed != stored.reviewed.len() {
        storage::write_json_secret(p, &stored)?;
    }
    Ok(changed)
}
// Mirrored worker saves bypass the agent tool. Read under the writer lock
// so a delayed notification cannot undo a later save.
pub(crate) fn sync_workers(session: &str) -> Result<()> {
    let write = crate::todo::TodoWrite::lock(session)?;
    let todos = write.load()?;
    record_workers(session, &todos)
}
pub fn record(session: &str, input: &Input, plan: Option<(&TodoPlan, &[TodoItem])>) -> Result<()> {
    update(&path(session)?, input, plan)?;
    crate::timeline_reports::schedule(session);
    Ok(())
}
