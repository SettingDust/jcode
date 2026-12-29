use super::{Feed, Node};
use crate::timeline_reports::Report;
use serde::Serialize;
use std::collections::HashMap;

/// Rows refer to the original data. Clients own layout and the reading cursor.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub id: String,
    pub kind: &'static str,
    pub level: &'static str,
    pub labels: Vec<String>,
    pub minutes: u32,
}

impl Node {
    pub fn source_key(&self) -> String {
        format!("{}@{}", self.id, self.seq)
    }

    fn level(&self) -> &'static str {
        if matches!(
            self.status.as_str(),
            "failed" | "blocked" | "needs_user" | "needs_review"
        ) || matches!(self.kind.as_str(), "result" | "decision")
        {
            "overview"
        } else if matches!(self.kind.as_str(), "task" | "delegation") {
            "detail"
        } else {
            "standard"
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

    pub fn projection(&self, reports: &[Report]) -> Vec<Row> {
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
        let mut rows = Vec::with_capacity(self.nodes.len() + reports.len());
        for n in &self.nodes {
            let task_labels = n
                .task_ids
                .iter()
                .filter_map(|id| labels.get(&(n.objective_id.as_str(), id.as_str())).cloned())
                .collect();
            rows.push((
                (n.at, n.seq),
                Row {
                    id: n.id.clone(),
                    kind: "work",
                    level: n.level(),
                    labels: task_labels,
                    minutes: 0,
                },
            ));
        }
        for r in reports {
            if r.text.trim().is_empty() && r.summary.progress.is_empty() {
                continue;
            }
            rows.push((
                (r.end, 0),
                Row {
                    id: r.id.clone(),
                    kind: "summary",
                    level: "overview",
                    labels: vec![],
                    minutes: r.minutes,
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
    fn mixed_rows_use_goal_scoped_labels_and_stable_ties() {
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
        let report: Report = serde_json::from_value(
            serde_json::json!({"id":"r","start":0,"end":20,"minutes":15,"model":"","text":"摘要"}),
        )
        .unwrap();
        let rows = feed.projection(&[report]);
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["n3", "n2", "n1", "r"]
        );
        assert!(rows[0].labels.is_empty());
        assert_eq!(rows[1].labels, ["旧任务"]);
        assert_eq!(rows[2].labels, ["01"]);
        assert_eq!(
            rows.iter().map(|r| r.level).collect::<Vec<_>>(),
            ["standard", "overview", "detail", "overview"]
        );
    }
}
