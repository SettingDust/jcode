use super::progress::check_verdict;
use super::{Feed, Node};
use serde::Serialize;
use std::collections::HashMap;

/// Rows refer to the original data. Clients own layout and the reading cursor.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub id: String,
    pub level: &'static str,
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
}

impl Node {
    pub fn source_key(&self) -> String {
        format!("{}@{}", self.id, self.seq)
    }

    pub fn attention(&self) -> Option<&'static str> {
        match self.status.as_str() {
            "needs_user" | "needs_review" => return Some("action"),
            "failed" | "blocked" => return Some("failure"),
            "completed"
                if self
                    .history
                    .iter()
                    .rev()
                    .find(|n| n.seq < self.seq)
                    .is_some_and(|n| matches!(n.status.as_str(), "failed" | "blocked")) =>
            {
                return Some("recovery");
            }
            "" if self.kind == "verification" => {
                let (name, passed) = check_verdict(&self.title)?;
                if !passed {
                    return Some("failure");
                }
                if self
                    .history
                    .iter()
                    .rev()
                    .find(|n| n.seq < self.seq)
                    .is_some_and(|n| {
                        n.kind == "verification"
                            && n.status.is_empty()
                            && check_verdict(&n.title) == Some((name, false))
                    })
                {
                    return Some("recovery");
                }
            }
            _ => {}
        }
        match self.kind.as_str() {
            "result" => Some("result"),
            "decision" => Some("decision"),
            _ => None,
        }
    }
}

impl Feed {
    /// Bare IDs still address the current work for interactive commands.
    /// Report sources are pinned to the immutable version used at ingestion.
    pub fn source(&self, key: &str) -> Option<&Node> {
        let Some((id, seq)) = key.rsplit_once('@') else {
            return self.nodes.iter().find(|n| n.id == key);
        };
        let seq: u64 = seq.parse().ok()?;
        let n = self.nodes.iter().find(|n| n.id == id)?;
        n.history
            .iter()
            .chain(std::iter::once(n))
            .find(|v| v.seq == seq)
    }

    pub fn projection(&self) -> Vec<Row> {
        let mut labels = HashMap::new();
        for goal in &self.objectives {
            for (i, task) in goal
                .tasks
                .iter()
                .filter(|t| t.status != "cancelled")
                .enumerate()
            {
                let text = if goal.id == self.current {
                    format!("{:02}", i + 1)
                } else {
                    task.title.chars().take(6).collect()
                };
                if !text.is_empty() {
                    labels.insert((goal.id.as_str(), task.id.as_str()), text);
                }
            }
        }
        let mut rows = Vec::with_capacity(self.nodes.len());
        for n in &self.nodes {
            let task_labels = n
                .task_ids
                .iter()
                .filter_map(|id| labels.get(&(n.objective_id.as_str(), id.as_str())).cloned())
                .collect();
            let attention = n.attention();
            let level = if attention.is_some() {
                "overview"
            } else if matches!(n.kind.as_str(), "task" | "delegation") {
                "detail"
            } else {
                "standard"
            };
            rows.push((
                (n.at, n.seq),
                Row {
                    id: n.id.clone(),
                    attention,
                    level,
                    labels: task_labels,
                    delivery: n.delivery.as_ref().map(super::Delivery::label),
                },
            ));
        }
        rows.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        rows.into_iter().map(|(_, row)| row).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline_feed::{Objective, Task};
    #[test]
    fn work_rows_use_goal_scoped_labels_and_stable_ties() {
        let mut feed = Feed {
            current: "now".into(),
            ..Default::default()
        };
        for (id, title) in [("then", "旧任务"), ("now", "当前")] {
            feed.objectives.push(Objective {
                id: id.into(),
                tasks: vec![Task {
                    id: "a".into(),
                    title: title.into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
        for (seq, goal, kind) in [
            (1, "now", "task"),
            (2, "then", "result"),
            (3, "", "progress"),
        ] {
            feed.nodes.push(Node {
                id: format!("n{seq}"),
                seq,
                at: 20,
                objective_id: goal.into(),
                task_ids: vec!["a".into()],
                kind: kind.into(),
                ..Default::default()
            });
        }
        let rows = feed.projection();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["n3", "n2", "n1"]
        );
        assert!(rows[0].labels.is_empty());
        assert_eq!(rows[1].labels, ["旧任务"]);
        assert_eq!(rows[2].labels, ["01"]);
        assert_eq!(
            rows.iter().map(|r| r.level).collect::<Vec<_>>(),
            ["standard", "overview", "detail"]
        );
    }

    #[test]
    fn named_check_recovery_requires_the_same_check_and_an_unambiguous_status() {
        let mut n = Node {
            kind: "verification".into(),
            title: "`layout::minutes` 测试失败。".into(),
            seq: 1,
            ..Default::default()
        };
        assert_eq!(n.attention(), Some("failure"));
        n.history.push(n.clone());
        n.seq = 2;
        n.title = "`layout::other` 复测通过。".into();
        assert_eq!(n.attention(), None);
        n.title = "`layout::minutes` 复测通过。".into();
        assert_eq!(n.attention(), Some("recovery"));
        n.status = "needs_review".into();
        assert_eq!(n.attention(), Some("action"));
        n.status = "in_progress".into();
        assert_eq!(n.attention(), None);
    }
}
