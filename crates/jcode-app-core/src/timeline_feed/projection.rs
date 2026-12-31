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
    pub overview_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_status: Option<&'static str>,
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

// Shorten only an independent result clause. Do not lose a qualification,
// a negative verdict or a second outcome in order to fit a narrow column.
fn overview_title(n: &Node, title: &str) -> Option<String> {
    if n.kind != "result"
        || title.chars().count() <= 16
        || !matches!(n.status.as_str(), "" | "completed")
    {
        return None;
    }
    let (first, rest) = title.split_once(['，', '。', '；'])?;
    let first = first.trim();
    // Preserve independent clauses, in particular caveats. Only omit an
    // explanation if the title already states the outcome on its own.
    if first.chars().count() < 5 || !first.contains('已') {
        return None;
    }
    static EXPLANATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:支持|包括|例如|保留|可通过|优先处理|覆盖|详见|新增)[^，。；]+[。]?$")
            .unwrap()
    });
    static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"[未不无仅待需但尚仍暂]|失败|回滚|限制|阻塞|中断|异常|除外|部分|跳过|取消|风险|错误|警告|超时|缺失|[a-zA-Z]"
    ).unwrap()
    });
    let rest = rest.trim();
    (EXPLANATION.is_match(rest) && !QUALIFIER.is_match(rest)).then(|| first.to_owned())
}

// Only fill gaps in the display. Never rewrite a source node, its history,
// or the delivery facts associated with a specific revision.
fn display_status(n: &Node, attention: Option<&str>) -> Option<&'static str> {
    if !n.status.is_empty() {
        return None;
    }
    match attention {
        Some("failure") => Some("failed"),
        Some("action") => Some("needs_review"),
        Some("recovery") => Some("completed"),
        Some("result") => match n.delivery.as_ref()?.deployment {
            Some(super::Deployment::Deployed) => Some("completed"),
            Some(super::Deployment::RolledBack) => Some("rolled_back"),
            _ => None,
        },
        _ => None,
    }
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

    // Keep originals addressable by report/source key. Only identical automatic
    // completions with no intervening transition for this task are replays.
    pub fn displayed_nodes(&self) -> impl Iterator<Item = &Node> {
        let mut last = HashMap::new();
        self.nodes.iter().filter(move |&n| {
            if !matches!(n.kind.as_str(), "task" | "delegation") {
                return true;
            }
            let [task] = n.task_ids.as_slice() else {
                return true;
            };
            let plain = |node: &Node| {
                node.kind == "task"
                    && node.status == "completed"
                    && node.source.is_empty()
                    && node.work_id.is_empty()
                    && node.history.is_empty()
                    && node.delivery.is_none()
                    && node.evidence.is_empty()
                    && node.metric.is_empty()
                    && node.verification.is_empty()
            };
            let previous = last.insert((&n.objective_id, task), n);
            task.is_empty()
                || n.objective_id.is_empty()
                || !plain(n)
                || !previous.is_some_and(|p| {
                    plain(p) && p.seq < n.seq && p.title == n.title && p.detail == n.detail
                })
        })
    }

    pub fn projection(&self) -> Vec<Row> {
        let mut labels = HashMap::new();
        let mut goals = HashMap::new();
        let mut titles = HashMap::new();
        let mut deliveries = HashMap::new();
        for n in &self.nodes {
            if n.kind == "result"
                && n.status == "completed"
                && n.delivery
                    .as_ref()
                    .is_some_and(|d| d.deployment == Some(super::Deployment::Deployed))
            {
                deliveries.entry(n.objective_id.as_str()).or_insert(n.seq);
            }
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
        for n in self.displayed_nodes() {
            let task_labels: Vec<_> = n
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
            // No task number for records outside the archived plan. Keep the
            // original objective and avoid inventing a task or renumbering it.
            let origin = if task_labels.is_empty()
                && !n.task_ids.is_empty()
                && matches!(n.kind.as_str(), "task" | "delegation")
                && deliveries
                    .get(n.objective_id.as_str())
                    .is_some_and(|end| n.seq > *end)
                && self.objectives.iter().any(|o| {
                    o.id == n.objective_id && o.closed() && n.task_ids.iter().all(|id| !o.owns(id))
                }) {
                Some("交付后记录".to_owned())
            } else if n.objective_id != self.current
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
            let headline = headline(n);
            let short = overview_title(n, headline.as_deref().unwrap_or(&n.title));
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
                    headline,
                    overview_title: short,
                    display_status: display_status(n, attention),
                    summary: plain(&n.detail),
                },
            ));
        }
        rows.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        // Parallel work can share an opening clause. Never shorten two
        // different titles to the same visible result.
        let mut counts = HashMap::new();
        for (_, row) in &rows {
            if let Some(short) = &row.overview_title {
                *counts.entry(short.clone()).or_insert(0usize) += 1;
            }
        }
        rows.into_iter()
            .map(|(_, mut row)| {
                if row
                    .overview_title
                    .as_ref()
                    .is_some_and(|s| counts[s] > 1 || titles.contains_key(s.as_str()))
                {
                    row.overview_title = None;
                }
                row
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline_feed::{Objective, Task};
    #[test]
    fn overview_titles_keep_limits_parallel_identity_and_original_sources() {
        let title = "原生会话树已更新，支持返回原位置和多分支浏览";
        let mut f = Feed::default();
        let n = Node {
            id: "task-a".into(),
            seq: 1,
            title: title.into(),
            kind: "result".into(),
            ..Default::default()
        };
        f.nodes.push(n.clone());
        let row = f.projection().remove(0);
        assert_eq!(row.overview_title.as_deref(), Some("原生会话树已更新"));
        assert_eq!(row.headline, None);
        assert_eq!(f.source("task-a@1").unwrap().title, title);
        for suffix in [
            "支持切换但尚未部署",
            "需要重启后才会生效",
            "包括失败后仍未恢复的记录",
            "旧版本只读，回滚中",
        ] {
            f.nodes[0].title = format!("原生会话树已更新，{suffix}");
            assert_eq!(f.projection()[0].overview_title, None);
        }
        f.nodes[0] = n.clone();
        f.nodes.push(Node {
            id: "task-b".into(),
            seq: 2,
            title: "原生会话树已更新，支持浏览多层的折叠记录".into(),
            ..n
        });
        let rows = f.projection();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.overview_title.is_none()));
    }

    #[test]
    fn display_status_uses_current_delivery_without_overriding_explicit_facts() {
        use super::super::Deployment::*;
        let node = Node {
            kind: "result".into(),
            ..Default::default()
        };
        for (deployment, expected) in [
            (None, None),
            (Some(NotDeployed), None),
            (Some(RolledBack), Some("rolled_back")),
            (Some(Deployed), Some("completed")),
        ] {
            let mut f = Feed::default();
            f.nodes.push(Node {
                delivery: Some(Delivery {
                    scope: "本机".into(),
                    committed: true,
                    verified: true,
                    deployment,
                }),
                ..node.clone()
            });
            assert_eq!(f.projection()[0].display_status, expected);
            assert!(f.nodes[0].status.is_empty());
            for explicit in ["failed", "needs_review", "in_progress", "blocked"] {
                f.nodes[0].status = explicit.into();
                assert!(f.projection()[0].display_status.is_none());
            }
        }
        let n = Node {
            kind: "verification".into(),
            title: "`check` 未通过".into(),
            ..Default::default()
        };
        assert_eq!(display_status(&n, Some("failure")), Some("failed"));
        assert_eq!(display_status(&n, Some("recovery")), Some("completed"));
    }

    #[test]
    fn replay_hides_only_unchanged_completions_and_preserves_sources() {
        let mut feed = Feed {
            current: "g".into(),
            ..Default::default()
        };
        feed.objectives.push(Objective {
            id: "g".into(),
            status: "completed".into(),
            tasks: ["a", "b"]
                .map(|id| Task {
                    id: id.into(),
                    status: "completed".into(),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        });
        let row = |seq, goal: &str, id: &str, status: &str| Node {
            id: format!("n{seq}"),
            seq,
            at: seq as i64,
            objective_id: goal.into(),
            kind: "task".into(),
            title: id.into(),
            task_ids: vec![id.into()],
            status: status.into(),
            ..Default::default()
        };
        feed.nodes = vec![
            row(1, "g", "a", "completed"),
            row(2, "g", "b", "completed"),
            row(3, "g", "a", "completed"),
            row(4, "other", "a", "completed"),
        ];
        assert_eq!(feed.todo_summary(&feed.objectives[0]), ["b"]);
        assert_eq!(feed.source("n3@3").unwrap().seq, 3);
        feed.nodes.extend([
            row(5, "g", "a", "failed"),
            row(6, "g", "a", "completed"),
            Node {
                evidence: "log".into(),
                ..row(7, "g", "a", "completed")
            },
            Node {
                kind: "result".into(),
                delivery: Some(Delivery {
                    scope: "local".into(),
                    committed: true,
                    verified: true,
                    deployment: Some(crate::timeline_feed::Deployment::Deployed),
                }),
                task_ids: vec![],
                ..row(8, "g", "", "completed")
            },
            row(9, "g", "extra", "completed"),
        ]);
        let rows = feed.projection();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["n9", "n8", "n7", "n6", "n5", "n4", "n2", "n1"]
        );
        assert_eq!(rows[0].origin.as_deref(), Some("交付后记录"));
        assert!(rows[0].labels.is_empty());
        assert_eq!(feed.nodes.len(), 9);
    }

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
