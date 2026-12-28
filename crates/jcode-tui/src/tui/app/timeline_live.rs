//! Both clients browse the same public node IDs. Read state stays local.
use super::App;
use crate::timeline_feed::{Feed, Node};
use crate::tui::TimelineView;
use crossterm::event::KeyCode;
use std::fmt::Write;
#[derive(Default)]
pub(super) struct Browser {
    pub feed: Feed,
    pub task: Option<String>,
    pub cursor: usize,
    pub open: bool,
    pub focus_tasks: bool,
    pub task_index: usize,
    pub folded: bool,
    filter: usize,
    away: Option<u64>,
    brief: String,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_node_and_draft_survive_new_activity() {
        let mut app = App::new_for_remote(None);
        app.input = "已有草稿".into();
        let b = &mut app.timeline.browser;
        b.feed.nodes.push(Node {
            id: "n1".into(),
            title: "目标".into(),
            ..Default::default()
        });
        b.open = true;
        let mut feed = b.feed.clone();
        feed.nodes.push(Node {
            id: "n2".into(),
            ..Default::default()
        });
        b.refresh(feed);
        let node = b.selected().unwrap().clone();
        assert_eq!(node.id, "n1");
        app.quote_node(&node, "请核对");
        assert_eq!(app.input, "已有草稿\n\n[引用 · n1 · 目标]\n请核对");
        assert_eq!(app.cursor_pos, app.input.len());
    }
    #[test]
    fn filter_preserves_plan_and_omits_unrelated_events() {
        let mut b = Browser::default();
        b.feed.current = "o".into();
        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "o".into(),
            title: "位置".into(),
            tasks: vec![crate::timeline_feed::Task {
                id: "t".into(),
                title: "测试".into(),
                status: "completed".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        for id in ["linked", "other"] {
            b.feed.nodes.push(Node {
                title: id.into(),
                objective_id: "o".into(),
                task_ids: if id == "linked" {
                    vec!["t".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            })
        }
        assert!(b.render().contains("other"));
        b.task = Some("t".into());
        let s = b.render();
        assert!(s.contains("╭─") && s.contains("╰─"));
        b.feed.revision = 1;
        b.visibility(false);
        b.feed.nodes.push(Node {
            seq: 2,
            kind: "decision".into(),
            title: "改用新坐标".into(),
            ..Default::default()
        });
        assert!(b.visibility(true));
        assert!(b.render().contains("改用新坐标"));
        assert!(s.contains("1/1") && s.contains("linked") && !s.contains("other"));
    }
}
fn icon(s: &str) -> &'static str {
    match s {
        "completed" => "\u{eba4}",
        "in_progress" => "\u{f192}",
        "waiting" => "\u{f4e3}",
        "blocked" | "needs_user" | "needs_review" => "\u{ea6c}",
        "failed" => "\u{ea87}",
        "pending" => "\u{eabc}",
        "cancelled" => "\u{ea76}",
        _ => "\u{f101d}",
    }
}
fn line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
impl Browser {
    pub(super) fn visibility(&mut self, visible: bool) -> bool {
        if !visible {
            if self.feed.revision > 0 {
                self.away.get_or_insert(self.feed.revision);
            }
            return false;
        }
        let Some(rev) = self.away.take() else {
            return false;
        };
        let updates = self.feed.nodes.iter().rev().take_while(|n| n.seq > rev);
        let count = updates.clone().count();
        if count == 0 {
            return false;
        }
        let highlights = updates
            .filter(|n| {
                matches!(n.kind.as_str(), "result" | "decision" | "verification")
                    || matches!(
                        n.status.as_str(),
                        "needs_user" | "failed" | "needs_review" | "blocked"
                    )
            })
            .take(2)
            .map(|n| line(&n.title))
            .collect::<Vec<_>>();
        self.brief = if highlights.is_empty() {
            format!("新增 {count} 条")
        } else {
            format!("离开期间 · {count} 条更新\n{}", highlights.join(" · "))
        };
        true
    }
    pub(super) fn refresh(&mut self, feed: Feed) {
        if feed.current != self.feed.current {
            let away = self.away;
            *self = Self {
                away,
                ..Default::default()
            };
        }
        let id = self
            .selected()
            .filter(|_| self.open || self.cursor != 0)
            .map(|n| n.id.clone());
        self.feed = feed;
        let tasks = self
            .feed
            .objective()
            .into_iter()
            .flat_map(|o| o.tasks.iter())
            .filter(|t| t.status != "cancelled")
            .collect::<Vec<_>>();
        if !tasks.iter().any(|t| Some(&t.id) == self.task.as_ref()) {
            self.task = None;
        }
        self.task_index = self.task_index.min(tasks.len().saturating_sub(1));
        self.focus_tasks &= !tasks.is_empty();
        let pos = id.and_then(|id| self.nodes().position(|n| n.id == id));
        self.open &= pos.is_some();
        self.cursor = pos.unwrap_or(0);
    }
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        let matches = |n: &&Node| {
            // Keep state changes in the journal, but avoid repeating the visible Todo state.
            if self.task.is_none()
                && self.filter == 0
                && !self.folded
                && n.kind == "task"
                && n.detail.is_empty()
                && n.objective_id == self.feed.current
                && self.feed.objective().is_some_and(|o| {
                    o.tasks
                        .iter()
                        .filter(|t| t.status != "cancelled")
                        .skip(self.task_index.saturating_sub(4))
                        .take(6)
                        .any(|t| {
                            n.task_ids.contains(&t.id) && t.status == n.status && t.title == n.title
                        })
                })
            {
                return false;
            }
            self.task
                .as_ref()
                .is_none_or(|t| n.objective_id == self.feed.current && n.task_ids.contains(t))
                && match self.filter {
                    1 => {
                        matches!(n.kind.as_str(), "verification" | "result" | "decision")
                            || n.status == "completed"
                    }
                    2 => matches!(
                        n.status.as_str(),
                        "failed" | "needs_user" | "blocked" | "needs_review"
                    ),
                    _ => true,
                }
        };
        let mut current = self
            .feed
            .nodes
            .iter()
            .rev()
            .filter(matches)
            .filter(|n| n.objective_id == self.feed.current);
        let hero = current
            .clone()
            .find(|n| {
                matches!(
                    n.kind.as_str(),
                    "decision" | "verification" | "result" | "progress" | "discovery"
                )
            })
            .or_else(|| current.next());
        hero.into_iter().chain(
            self.feed
                .nodes
                .iter()
                .rev()
                .filter(matches)
                .filter(move |n| hero.is_none_or(|h| !std::ptr::eq(h, *n))),
        )
    }
    fn selected(&self) -> Option<&Node> {
        self.nodes().nth(self.cursor)
    }
    pub fn render(&self) -> String {
        let Some(goal) = self.feed.objective() else {
            return String::new();
        };
        let mut s = String::new();
        let tasks = goal
            .tasks
            .iter()
            .filter(|t| t.status != "cancelled")
            .collect::<Vec<_>>();
        if !self.brief.is_empty() {
            let _ = writeln!(s, "{}", self.brief);
        }
        let state = match goal.status.as_str() {
            "completed"
                if tasks.iter().any(|t| {
                    matches!(t.status.as_str(), "in_progress" | "pending" | "waiting")
                }) =>
            {
                "目标已完成 · 仍有关联任务"
            }
            "completed" => "已完成",
            "cancelled" => "已取消",
            "blocked" => "受阻",
            "needs_review" => "待确认",
            _ => "进行中",
        };
        let _ = writeln!(s, "◆ {state}");
        let mut completed = std::collections::HashMap::new();
        for n in self.feed.nodes.iter().rev().filter(|n| {
            n.objective_id == goal.id
                && matches!(n.kind.as_str(), "task" | "delegation")
                && n.status == "completed"
        }) {
            for id in &n.task_ids {
                completed.entry(id).or_insert(n.at);
            }
        }
        let start = self.task_index.saturating_sub(4);
        let linked = self
            .selected()
            .filter(|n| n.objective_id == goal.id)
            .and_then(|n| {
                tasks
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(6)
                    .find(|(i, t)| {
                        (!self.folded || *i == self.task_index) && n.task_ids.contains(&t.id)
                    })
                    .map(|(i, _)| i)
            });
        if !tasks.is_empty() {
            let _ = writeln!(
                s,
                "\u{eab3} Todo  {}/{}",
                tasks.iter().filter(|t| t.status == "completed").count(),
                tasks.len()
            );

            for (i, t) in tasks.iter().enumerate().skip(start).take(6) {
                if self.folded && i != self.task_index {
                    continue;
                }
                let mark = if self.focus_tasks && i == self.task_index {
                    "›"
                } else if self.task.as_ref() == Some(&t.id) {
                    "│"
                } else {
                    " "
                };
                let stage = if tasks.iter().any(|x| x.phase != tasks[0].phase) {
                    format!("{} · ", t.phase)
                } else {
                    String::new()
                };
                let rail = match linked {
                    Some(k) if k == i => "╭─",
                    Some(k) if k < i => "│ ",
                    _ => "  ",
                };
                let _ = writeln!(
                    s,
                    "{rail}{mark} {} {stage}{}  {}",
                    icon(&t.status),
                    line(&t.title),
                    match t.status.as_str() {
                        "completed" => completed
                            .get(&t.id)
                            .and_then(|at| chrono::DateTime::from_timestamp(*at, 0))
                            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
                            .unwrap_or_default(),
                        "in_progress" => "进行中".into(),
                        "needs_user" => "需要你".into(),
                        "waiting" => "等待中".into(),
                        "pending" => "待开始".into(),
                        _ => String::new(),
                    }
                );
                if !t.reason.is_empty() {
                    let rail = if linked.is_some_and(|k| k <= i) {
                        "│"
                    } else {
                        " "
                    };
                    let _ = writeln!(s, "{rail}   └ {}", line(&t.reason));
                }
            }
        }
        let _ = writeln!(
            s,
            "{} {}",
            if linked.is_some() { "│" } else { " " },
            if self.filter == 1 {
                "时间线 · 结果  F 切换"
            } else if self.filter == 2 {
                "时间线 · 需关注  F 切换"
            } else if self.task.is_some() {
                "时间线 · 已筛选  Esc 清除"
            } else {
                "时间线 · 当前结果"
            }
        );
        let mut last = goal.id.as_str();
        if self.nodes().next().is_none() {
            s.push_str("│ 暂无对应进展\n");
        }
        for (i, n) in self
            .nodes()
            .enumerate()
            .skip(self.cursor.saturating_sub(2))
            .take(15)
        {
            if last != n.objective_id
                && self.feed.objectives.len() > 1
                && let Some(o) = self.feed.objectives.iter().find(|o| o.id == n.objective_id)
            {
                let rail = if linked.is_some() && i <= self.cursor {
                    "│"
                } else {
                    " "
                };
                let _ = writeln!(s, "{rail} ── {}", line(&o.title));
            }
            last = &n.objective_id;
            let time = chrono::DateTime::from_timestamp(n.at, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
                .unwrap_or_default();
            let active = !self.focus_tasks && self.cursor == i;
            let state_icon = if matches!(n.status.as_str(), "failed" | "blocked" | "needs_user") {
                "!"
            } else {
                icon(&n.status)
            };
            let _ = writeln!(
                s,
                "{}{} {time}  {} {}",
                if linked.is_some() && i == self.cursor {
                    "╰─"
                } else if linked.is_some() && i < self.cursor {
                    "│ "
                } else {
                    "  "
                },
                if active { "›" } else { "│" },
                state_icon,
                line(&n.title)
            );
            if active && !self.open {
                for (prefix, value) in [
                    ("◉", &n.metric),
                    ("│", &n.detail),
                    ("◉", &n.verification),
                    ("┊", &n.evidence),
                ] {
                    if !value.is_empty() {
                        let _ = writeln!(s, "{prefix} {}", line(value));
                    }
                }
            } else if !active && !n.detail.is_empty() && n.detail != n.title {
                let _ = writeln!(s, "┊         {}", line(&n.detail));
            }
            if active && !self.open && self.cursor == 0 {
                s.push_str("┊ 历史进展 · 最新在前\n");
            }
            if active && self.open {
                let _ = writeln!(
                    s,
                    "  {} · {}\n{}\nD 讨论   Ctrl+R 引用",
                    n.id,
                    n.kind,
                    n.description()
                );
            }
        }
        if self.focus_tasks {
            s.push_str("\nSpace 筛选  Enter 折叠  Tab 返回");
        }
        s
    }
}
impl App {
    pub(super) fn quote_node(&mut self, node: &Node, text: &str) {
        self.cursor_pos = self.input.len();
        let sep = if self.input.is_empty() { "" } else { "\n\n" };
        super::input::insert_input_text(
            self,
            &format!(
                "{sep}[引用 · {} · {}]\n{}",
                node.id,
                line(&node.title),
                text
            ),
        );
        self.diff_pane_focus = false;
    }
    pub(super) fn feed_key(&mut self, key: KeyCode, ctrl: bool) -> bool {
        if !self.timeline_visible() || self.timeline.view != TimelineView::Live {
            return false;
        }
        let b = &mut self.timeline.browser;
        let Some(obj) = b.feed.objective() else {
            return false;
        };
        let tasks = obj
            .tasks
            .iter()
            .filter(|t| t.status != "cancelled")
            .collect::<Vec<_>>();
        if ctrl {
            if !b.focus_tasks
                && key == KeyCode::Char('r')
                && let Some(node) = b.selected().cloned()
            {
                self.quote_node(&node, "");
                return true;
            }
            return false;
        }
        b.brief.clear();
        match key {
            KeyCode::Tab if !tasks.is_empty() => {
                b.focus_tasks = !b.focus_tasks;
                b.open = false;
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') => {
                let down = matches!(key, KeyCode::Down | KeyCode::Char('j'));
                let len = if b.focus_tasks {
                    tasks.len()
                } else {
                    b.nodes().count()
                };
                let pos = if b.focus_tasks {
                    &mut b.task_index
                } else {
                    &mut b.cursor
                };
                *pos = if down {
                    (*pos + 1).min(len.saturating_sub(1))
                } else {
                    pos.saturating_sub(1)
                };
                b.open = false
            }
            KeyCode::Char(' ') if b.focus_tasks => {
                b.task = tasks.get(b.task_index).map(|t| t.id.clone());
                b.focus_tasks = false;
                b.cursor = 0;
                b.open = false
            }
            KeyCode::Enter if b.focus_tasks => b.folded = !b.folded,
            KeyCode::Enter => b.open = !b.open,
            KeyCode::End => {
                b.cursor = 0;
                b.open = false
            }
            KeyCode::Esc if b.open => b.open = false,
            KeyCode::Char('f') if !b.focus_tasks => {
                b.filter = (b.filter + 1) % 3;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.filter != 0 => {
                b.filter = 0;
                b.cursor = 0;
            }
            KeyCode::Esc if b.task.is_some() => {
                b.task = None;
                b.cursor = 0
            }
            KeyCode::Char('r') => return self.journal_command("reports"),
            KeyCode::Char('d') if !b.focus_tasks => {
                let Some(n) = b.selected() else { return false };
                let cmd = format!("discuss {}", n.id);
                return self.journal_command(&cmd);
            }
            _ => return false,
        }
        self.refresh_todos_view_now();
        self.diff_pane_scroll = 0;
        self.diff_pane_auto_scroll = false;
        true
    }
}
