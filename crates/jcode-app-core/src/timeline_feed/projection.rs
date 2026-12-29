use super::progress::check_verdict;
use super::{Delivery, Feed, Node};
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Rows refer to the original data. Clients own layout and the reading cursor.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub id: String,
    pub level: &'static str,
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    pub rank: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

// Display overrides only. Keep the original text for proof, history and quotes.
fn plain(text: &str) -> Option<String> {
    if !text.contains(['*', '`']) {
        return None;
    }
    static MARKUP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\*\*([^*\n]+)\*\*|`([^`\n]+)`").unwrap());
    match MARKUP.replace_all(text, "$1$2") {
        std::borrow::Cow::Owned(clean) => Some(clean),
        _ => None,
    }
}

fn headline(n: &Node) -> Option<String> {
    if n.kind == "verification"
        && let Some((name, verdict, _)) = super::progress::named_check(&n.title)
    {
        return Some(format!("{verdict} · {name}"));
    }
    plain(&n.title)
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
        let mut goals = HashMap::new();
        let mut titles = HashMap::new();
        for n in &self.nodes {
            let first = titles
                .entry(n.title.as_str())
                .or_insert(Some(n.objective_id.as_str()));
            if *first != Some(n.objective_id.as_str()) {
                *first = None;
            }
        }
        for goal in &self.objectives {
            goals.insert(goal.id.as_str(), goal.title.trim());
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
            let rank = match attention {
                Some("action" | "failure") => 0,
                Some("result" | "recovery") => 1,
                Some(_) => 2,
                None => 3,
            };
            // Avoid repeating a project label on every historical row. Keep it for
            // ambiguous titles and checks where the affected target matters.
            let origin = if n.objective_id != self.current
                && !n.objective_id.is_empty()
                && n.task_ids.is_empty()
                && (rank == 0 || n.kind == "verification" || titles[n.title.as_str()].is_none())
            {
                let name = goals
                    .get(n.objective_id.as_str())
                    .copied()
                    .unwrap_or_default();
                match name {
                    "" | "当前目标" => Some("其他目标".to_owned()),
                    name if n.title.contains(name) => None,
                    name => Some(name.to_owned()),
                }
            } else {
                None
            };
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
                    delivery: n.delivery.clone(),
                    rank,
                    origin,
                    headline: headline(n),
                    summary: plain(&n.detail),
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
    #[test]
    fn negative_check_is_urgent_without_rewriting_source() {
        let title = "`layout::minutes` 复测未通过。";
        let mut f = Feed::default();
        f.nodes.push(Node {
            title: title.into(),
            kind: "verification".into(),
            objective_id: "old".into(),
            seq: 1,
            ..Default::default()
        });
        let row = f.projection().remove(0);
        assert_eq!(
            (row.rank, row.attention, row.level),
            (0, Some("failure"), "overview")
        );
        assert_eq!(row.origin.as_deref(), Some("其他目标"));
        assert_eq!(
            row.headline.as_deref(),
            Some("复测未通过 · layout::minutes")
        );
        assert_eq!(f.nodes[0].title, title);
        let failed = f.nodes[0].clone();
        f.nodes[0].history.push(failed);
        f.nodes[0].seq = 2;
        f.nodes[0].title = "`layout::minutes` 复测通过。".into();
        let row = f.projection().remove(0);
        assert_eq!((row.rank, row.attention), (1, Some("recovery")));
    }
    #[test]
    fn compact_rows_keep_original_facts_and_disambiguate_only_when_needed() {
        let mut feed = Feed {
            current: "new".into(),
            ..Default::default()
        };
        feed.objectives.push(Objective {
            id: "old".into(),
            title: "桌面".into(),
            ..Default::default()
        });
        feed.nodes.push(Node {
            title: "**支持引用**".into(),
            detail: "保留 `draft_id` 和 a*b".into(),
            kind: "result".into(),
            objective_id: "old".into(),
            ..Default::default()
        });
        let r = feed.projection().remove(0);
        assert_eq!(r.origin, None);
        assert_eq!(r.headline.as_deref(), Some("支持引用"));
        assert_eq!(r.summary.as_deref(), Some("保留 draft_id 和 a*b"));
        assert_eq!(feed.nodes[0].detail, "保留 `draft_id` 和 a*b");
        feed.nodes.push(Node {
            objective_id: "new".into(),
            ..feed.nodes[0].clone()
        });
        let rows = feed.projection();
        assert_eq!(rows[0].origin.as_deref(), Some("桌面"));
        assert_eq!(rows[1].origin, None);
    }
}
