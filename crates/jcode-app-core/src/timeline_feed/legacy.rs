//! Compatibility projections for unversioned snapshots only.
use super::*;
// Require one exact automatic mirror per task, all in the same second.
// Separate explicit activity references from the automatic task history.
fn replay_batch<'a>(
    nodes: &'a [Node],
    objective: &str,
    tasks: &[Task],
) -> Option<std::collections::HashSet<&'a str>> {
    use std::collections::{HashMap, HashSet};
    let expected: HashMap<_, _> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    if expected.len() != tasks.len() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut refs = HashSet::new();
    let mut batch = None;
    for n in nodes.iter().filter(|n| n.objective_id == objective) {
        for id in &n.task_ids {
            let Some(task) = expected.get(id.as_str()) else {
                continue;
            };
            if !matches!(n.kind.as_str(), "task" | "delegation") {
                refs.insert(id.as_str());
                continue;
            }
            let automatic = if task.owner.is_empty() {
                n.kind == "task" && n.source.is_empty() && n.detail == task.reason
            } else {
                n.kind == "delegation" && n.source == format!("worker:{}:{}", id, task.owner)
            };
            if !automatic
                || n.task_ids.len() != 1
                || n.status != "completed"
                || n.title != task.title
                || !seen.insert(id)
                || *batch.get_or_insert(n.at) != n.at
            {
                return None;
            }
        }
    }
    (seen.len() == tasks.len()).then_some(refs)
}

impl Feed {
    // Old writers appended a second snapshot when the agent supplied its key.
    // Keep the explicit snapshot and reconcile only the two adjacent histories.
    pub(super) fn merge_legacy_plans(&mut self) {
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

        // A legacy copy generated exactly one completed mirror per task.
        // Keep the entire snapshot if any task has other history or references.
        for i in 1..self.objectives.len() {
            let (before, after) = self.objectives.split_at_mut(i);
            let obj = &mut after[0];
            if implicit_id(&obj.id) || obj.id.is_empty() || !stale_plan(before, &obj.tasks) {
                continue;
            }
            if replay_batch(&self.nodes, &obj.id, &obj.tasks).is_some_and(|refs| refs.is_empty()) {
                obj.tasks.clear();
            }
        }
    }

    // Project only on load: update() needs the complete cumulative snapshot.
    // Walk backwards so each comparison sees the untrimmed predecessor.
    pub(super) fn hide_replayed_prefixes(&mut self) {
        for i in (1..self.objectives.len()).rev() {
            let (before, after) = self.objectives.split_at_mut(i);
            let obj = &mut after[0];
            let Some(prev) = before.iter().rev().find(|o| !o.tasks.is_empty()) else {
                continue;
            };
            if implicit_id(&obj.id)
                || obj.id.is_empty()
                || !matches!(prev.status.as_str(), "completed" | "cancelled")
                || obj.tasks.len() < prev.tasks.len()
                || !prev
                    .tasks
                    .iter()
                    .zip(&obj.tasks)
                    .all(|(a, b)| !a.id.is_empty() && a.id == b.id)
            {
                continue;
            }
            let count = prev
                .tasks
                .iter()
                .zip(&obj.tasks)
                .take_while(|(a, b)| a.status == "completed" && a == b)
                .count();
            if count < 2 || count == obj.tasks.len() {
                continue;
            }
            let (prefix, rest) = obj.tasks.split_at(count);
            let Some(refs) = replay_batch(&self.nodes, &obj.id, prefix) else {
                continue;
            };
            if rest.iter().any(|t| prefix.iter().any(|p| p.id == t.id)) {
                continue;
            }
            let mut index = 0;
            obj.tasks.retain(|t| {
                index += 1;
                index > count || refs.contains(t.id.as_str())
            });
        }
    }
    // Only on load. A verification alone may be an intermediate check. Require
    // a completion in that batch and later mirrors before inferring a split.
    pub(super) fn project_follow_ups(&mut self) {
        use std::collections::HashSet;
        for i in (0..self.objectives.len()).rev() {
            let obj = &self.objectives[i];
            if obj.status != "completed" || obj.tasks.is_empty() {
                continue;
            }
            let events = self.nodes.iter().filter(|n| n.objective_id == obj.id);
            let result = events.clone().rev().find(|n| n.kind == "result");
            let Some(end) =
                result.or_else(|| events.clone().rev().find(|n| n.kind == "verification"))
            else {
                continue;
            };
            let inferred = result.is_none();
            if inferred
                && (implicit_id(&obj.id)
                    || !events.clone().any(|n| {
                        n.at == end.at
                            && n.seq < end.seq
                            && n.status == "completed"
                            && matches!(n.kind.as_str(), "task" | "delegation")
                            && obj
                                .tasks
                                .iter()
                                .any(|t| t.status == "completed" && n.task_ids.contains(&t.id))
                    }))
            {
                continue;
            }
            let mut known = HashSet::new();
            let mut late = HashSet::new();
            for n in events {
                if n.seq > end.seq
                    && (!inferred || n.at > end.at)
                    && matches!(n.kind.as_str(), "task" | "delegation")
                    && n.task_ids.len() == 1
                {
                    late.extend(n.task_ids.iter());
                } else {
                    known.extend(n.task_ids.iter());
                }
            }
            let Some(start) = obj
                .tasks
                .iter()
                .position(|t| late.contains(&t.id) && !known.contains(&t.id))
            else {
                continue;
            };
            let mut id = format!("follow-up:{}", obj.id);
            while self.objectives.iter().any(|o| o.id == id) {
                id.push('_');
            }
            let mut moved = HashSet::new();
            let mut tasks = Vec::new();
            for t in &obj.tasks[start..] {
                if known.contains(&t.id) || (!late.contains(&t.id) && t.status != "pending") {
                    continue;
                }
                moved.insert(t.id.clone());
                if !self.objectives[i + 1..].iter().any(|o| {
                    o.tasks.iter().any(|other| {
                        other.id == t.id && other.title == t.title && other.owner == t.owner
                    })
                }) {
                    tasks.push(t.clone());
                }
            }
            for n in &mut self.nodes {
                if n.objective_id == obj.id
                    && n.task_ids.len() == 1
                    && tasks.iter().any(|t| t.id == n.task_ids[0])
                {
                    n.objective_id.clone_from(&id);
                }
            }
            self.objectives[i].tasks.retain(|t| !moved.contains(&t.id));
            if !tasks.is_empty() {
                let status = if tasks.iter().all(|t| t.status == "completed") {
                    "completed"
                } else {
                    "in_progress"
                };
                self.objectives.insert(
                    i + 1,
                    Objective {
                        id,
                        title: "后续计划".into(),
                        status: status.into(),
                        tasks,
                    },
                );
            }
        }
    }
}
