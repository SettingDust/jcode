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
    before_filter: Option<String>,
    expanded_tracks: bool,
    expand_completed: bool,
    raw_events: bool,
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Browser {
        let mut b = Browser::default();
        b.feed.current = "o".into();
        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "o".into(),
            status: "completed".into(),
            ..Default::default()
        });
        for kind in ["decision", "result", "verification"] {
            b.feed.nodes.push(Node {
                id: kind.into(),
                title: kind.into(),
                kind: kind.into(),
                objective_id: "o".into(),
                task_ids: vec!["a".into()],
                ..Default::default()
            });
        }
        b
    }
    #[test]
    fn delivery_keeps_result_above_later_verification() {
        let mut b = sample();
        let text = b.render();
        assert!(text.contains("已交付"));
        assert!(text.find("result").unwrap() < text.find("verification").unwrap());
        assert_eq!(b.selected().unwrap().kind, "result");
        b.feed.nodes.push(Node {
            objective_id: "other".into(),
            title: "other".into(),
            ..Default::default()
        });
        assert_eq!(b.nodes().nth(1).unwrap().kind, "verification");
        b.raw_events = true;
        assert_eq!(b.selected().unwrap().kind, "verification");
        b.raw_events = false;
        b.feed.objectives[0].status = "in_progress".into();
        assert_eq!(b.selected().unwrap().kind, "verification");
    }
    #[test]
    fn clearing_filter_restores_node_after_insert() {
        let mut b = sample();
        b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
            id: "a".into(),
            ..Default::default()
        });
        b.cursor = 2;
        b.filter_task(Some("a".into()));
        let mut feed = b.feed.clone();
        feed.nodes.push(Node {
            id: "new".into(),
            objective_id: "o".into(),
            ..Default::default()
        });
        b.refresh(feed);
        b.filter_task(None);
        assert_eq!(b.selected().unwrap().id, "decision");
    }
    #[test]
    fn intervention_keeps_other_tracks_running() {
        let mut b = sample();
        b.feed.objectives[0].status = "in_progress".into();
        for i in 0..6 {
            b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
                id: i.to_string(),
                title: format!("任务{i}"),
                status: if i == 0 { "needs_user" } else { "in_progress" }.into(),
                owner: "session_Squirrel_123_xyz".into(),
                ..Default::default()
            });
        }
        let text = b.render();
        assert!(text.contains("需要你") && text.contains("Squirrel") && text.contains("另有 2 项"));
        assert!(!text.contains("任务5") && !text.contains("session_"));
        b.expanded_tracks = true;
        assert!(b.render().contains("任务5"));
    }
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
    fn timeline_remove_reference_keeps_both_draft_and_followup() {
        let mut app = App::new_for_remote(None);
        app.input = "已有草稿".into();
        let node = Node {
            id: "n1".into(),
            title: "复核".into(),
            ..Default::default()
        };
        app.quote_node(&node, "补充要求");
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;
        app.handle_key(KeyCode::F(8), KeyModifiers::NONE).unwrap();
        assert_eq!(app.input, "已有草稿\n补充要求");
        assert_eq!(app.cursor_pos, app.input.len());
        assert!(!app.remove_timeline_reference());
        app.quote_node(&node, "");
        app.cursor_pos = 3;
        crate::tui::ui::record_layout_snapshot(
            Rect::new(0, 0, 80, 14),
            None,
            None,
            Some(Rect::new(0, 14, 80, 6)),
        );
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            row: 14,
            column: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.input, "已有草稿\n补充要求");
        assert_eq!(app.cursor_pos, 3);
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
fn running(status: &str) -> bool {
    matches!(status, "in_progress" | "waiting") || intervention(status)
}
fn intervention(status: &str) -> bool {
    matches!(status, "needs_user" | "needs_review" | "blocked")
}
fn clock(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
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
fn track(lane: Option<usize>, count: usize, glyph: &str) -> String {
    let Some(index) = lane.filter(|&i| i < 4) else {
        return glyph.to_owned();
    };
    let trailing = count.min(4).saturating_sub(index + 1);
    format!("{}{glyph}{}", "│ ".repeat(index), " │".repeat(trailing))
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
        let id = self
            .selected()
            .filter(|_| self.open || self.cursor != 0)
            .map(|n| n.id.clone());
        let keep_open = self.open;
        if feed.current != self.feed.current {
            let away = self.away;
            *self = Self {
                away,
                ..Default::default()
            };
        }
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
        if !self.focus_tasks && self.task.is_none() && !self.folded {
            self.task_index = tasks
                .iter()
                .position(|t| t.status == "in_progress")
                .unwrap_or(0);
        }
        self.focus_tasks &= !tasks.is_empty();
        let pos = id.and_then(|id| self.nodes().position(|n| n.id == id));
        self.open = keep_open && pos.is_some();
        self.cursor = pos.unwrap_or(0);
    }
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        let summary = !self.raw_events
            && self.task.is_none()
            && self.filter == 0
            && self
                .feed
                .objective()
                .is_some_and(|o| matches!(o.status.as_str(), "completed" | "needs_review"));
        let matches = move |n: &&Node| {
            if summary
                && n.objective_id == self.feed.current
                && matches!(n.kind.as_str(), "task" | "delegation")
            {
                return false;
            }

            // Keep state changes in the journal, but avoid repeating the visible Todo state.
            if !self.raw_events
                && self.task.is_none()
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
        // Later checks belong in history, below the delivered result.
        let delivered = self
            .feed
            .objective()
            .is_some_and(|o| matches!(o.status.as_str(), "completed" | "needs_review"));
        let hero = if self.raw_events {
            current.next()
        } else {
            current
                .clone()
                .find(|n| delivered && n.kind == "result")
                .or_else(|| {
                    current
                        .clone()
                        .find(|n| {
                            matches!(
                                n.kind.as_str(),
                                "decision" | "verification" | "result" | "progress" | "discovery"
                            )
                        })
                        .or_else(|| current.next())
                })
        };
        let remaining = self
            .feed
            .nodes
            .iter()
            .rev()
            .filter(matches)
            .filter(move |n| hero.is_none_or(|h| !std::ptr::eq(h, *n)));
        hero.into_iter()
            .chain(
                remaining
                    .clone()
                    .filter(|n| n.objective_id == self.feed.current),
            )
            .chain(remaining.filter(|n| n.objective_id != self.feed.current))
    }
    fn selected(&self) -> Option<&Node> {
        self.nodes().nth(self.cursor)
    }
    fn filter_task(&mut self, id: Option<String>) {
        if self.task.is_none() && id.is_some() {
            self.before_filter = self.selected().map(|n| n.id.clone());
        }
        self.task = id;
        self.focus_tasks = false;
        self.open = false;
        self.cursor = 0;
        if self.task.is_none()
            && let Some(id) = self.before_filter.take()
        {
            let pos = self.nodes().position(|n| n.id == id);
            self.cursor = pos.unwrap_or(0);
        }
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
        let selected = self.selected();
        let history = selected.is_some_and(|n| n.objective_id != goal.id);
        let delivered = goal.status == "completed" && tasks.iter().all(|t| t.status == "completed");
        let compact = history && !self.focus_tasks
            || ((delivered || goal.status == "needs_review") && !self.expand_completed);
        let lanes = tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| running(&t.status))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let parallel = lanes.len() > 1;
        let start = self.task_index.saturating_sub(4);
        let linked = selected
            .filter(|n| !history && !compact && n.objective_id == goal.id)
            .and_then(|n| {
                tasks
                    .iter()
                    .enumerate()
                    .find(|(i, t)| {
                        n.task_ids.contains(&t.id)
                            && (!self.folded || *i == self.task_index)
                            && (*i >= start && *i < start + 6 || lanes.contains(i))
                    })
                    .map(|(i, _)| i)
            });
        let mut phases = std::collections::BTreeMap::<u32, (usize, usize)>::new();
        for t in &tasks {
            let counts = phases.entry(t.phase).or_default();
            counts.0 += usize::from(t.status == "completed");
            counts.1 += 1;
        }
        if !tasks.is_empty() {
            let done = tasks.iter().filter(|t| t.status == "completed").count();
            let _ = writeln!(
                s,
                "{} {} Todo\t{done}/{}",
                if self.focus_tasks && compact {
                    "◉"
                } else {
                    "◆"
                },
                if compact || self.folded { "›" } else { "⌄" },
                tasks.len()
            );
            if !history && tasks.len() <= 12 && (phases.len() > 1 || delivered) {
                let segments = tasks
                    .iter()
                    .take(12)
                    .map(|task| match task.status.as_str() {
                        "completed" => "━━",
                        "in_progress" => "╺━",
                        _ => "──",
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(s, "{} {segments}", if delivered { "●" } else { "×" });
            }
            if compact && history {
                if let Some(t) = tasks.get(self.task_index) {
                    let _ = writeln!(
                        s,
                        "× {:02} {}\tHome 定位",
                        self.task_index + 1,
                        line(&t.title)
                    );
                }
            } else if compact {
                let summary = phases
                    .keys()
                    .map(|p| format!("阶段 {p:02}"))
                    .collect::<Vec<_>>()
                    .join("  /  ");
                let _ = writeln!(s, "× {summary}");
            } else {
                let mut previous = None;
                for (i, t) in tasks.iter().enumerate() {
                    let current = self.task_index == i;
                    let rail = match linked {
                        Some(k) if k == i => "╭─",
                        Some(k) if k < i => "│ ",
                        _ => "  ",
                    };
                    let (done, total) = phases[&t.phase];
                    let collapsed = done == total
                        && (!self.focus_tasks || tasks[self.task_index].phase != t.phase)
                        && !self.expand_completed
                        && linked.is_none_or(|k| tasks[k].phase != t.phase);
                    if phases.len() > 1 && previous != Some(t.phase) && !self.folded {
                        let _ = writeln!(
                            s,
                            "{} {} 阶段 {:02}\t{done}/{total}",
                            if linked.is_some_and(|k| k < i) {
                                "│"
                            } else {
                                "×"
                            },
                            if collapsed { "›" } else { "⌄" },
                            t.phase
                        );
                        previous = Some(t.phase);
                    }
                    let lane = lanes.iter().position(|k| *k == i);
                    if collapsed && phases.len() > 1
                        || self.folded && !current
                        || !current
                            && (lane.is_some_and(|l| l >= 4 && !self.expanded_tracks)
                                || lane.is_none() && !(start..start + 6).contains(&i))
                    {
                        continue;
                    }
                    let mark = if self.focus_tasks && current {
                        "›"
                    } else if self.task.as_ref() == Some(&t.id) {
                        "│"
                    } else {
                        " "
                    };
                    let status = match t.status.as_str() {
                        "completed" => completed
                            .get(&t.id)
                            .map(|at| clock(*at))
                            .unwrap_or_default(),
                        "in_progress" if !t.owner.is_empty() => line(
                            t.owner
                                .strip_prefix("session_")
                                .and_then(|id| id.split_once('_'))
                                .map_or(&t.owner, |(name, _)| name),
                        ),
                        "in_progress" => "进行中".into(),
                        "waiting" => "等待中".into(),
                        "pending" => "待开始".into(),
                        "failed" => "失败".into(),
                        st if intervention(st) => "需要你".into(),
                        _ => line(&t.status),
                    };
                    let tracks = track(lane, lanes.len(), icon(&t.status));
                    let _ = writeln!(
                        s,
                        "{rail}{mark} {tracks} {:02} {}\t{status}",
                        i + 1,
                        line(&t.title)
                    );
                    if !t.reason.is_empty() && !intervention(&t.status) {
                        let _ = writeln!(s, "│   └ {}", line(&t.reason));
                    }
                }
                let hidden = lanes
                    .iter()
                    .skip(4)
                    .filter(|&&index| index != self.task_index)
                    .count();
                if hidden > 0 && !self.expanded_tracks && !self.folded {
                    let _ = writeln!(s, "◆ 另有 {hidden} 项并行\tTab 任务");
                }
            }
            for (i, t) in tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| intervention(&t.status))
            {
                let _ = writeln!(
                    s,
                    "! 需要你 · {:02} {}\n! {}\n! L 前往主对话",
                    i + 1,
                    line(&t.title),
                    line(&t.reason)
                );
            }
        }
        if goal.status == "needs_review" {
            s.push_str("! 待确认 · L 前往主对话反馈\n");
        }
        let heading = if self.filter == 1 {
            "时间线 · 结果  F 切换".into()
        } else if self.filter == 2 {
            "时间线 · 需关注  F 切换".into()
        } else if let Some((i, t)) = tasks
            .iter()
            .enumerate()
            .find(|(_, t)| Some(&t.id) == self.task.as_ref())
        {
            format!("时间线 · {:02} {}\tEsc 清除", i + 1, line(&t.title))
        } else if self.cursor > 0 {
            "时间线 · 回看中  End 回到当前".into()
        } else if self.raw_events {
            "时间线 · 原始记录\tV 关键进展".into()
        } else if delivered && selected.is_some_and(|n| n.kind == "result") {
            "时间线 · 已交付\tV 原始记录".into()
        } else if delivered {
            "时间线 · 已完成\tV 原始记录".into()
        } else if goal.status == "needs_review" {
            "时间线 · 待确认".into()
        } else if let Some(k) = linked {
            format!("时间线 · {}", line(&tasks[k].title))
        } else if parallel {
            format!("时间线 · {} 项并行", lanes.len())
        } else {
            "时间线 · 实时".into()
        };
        let _ = writeln!(s, "{} {heading}", if linked.is_some() { "│" } else { "─" });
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
                if i > self.cursor && !history {
                    let _ = writeln!(
                        s,
                        "× › 上一目标 · {}  {done}/{plan}",
                        line(&o.title),
                        done = o.tasks.iter().filter(|t| t.status == "completed").count(),
                        plan = o.tasks.iter().filter(|t| t.status != "cancelled").count()
                    );
                    break;
                }
                let rail = if linked.is_some() && i <= self.cursor {
                    "│"
                } else {
                    " "
                };
                let plan = o.tasks.iter().filter(|t| t.status != "cancelled").count();
                let done = o.tasks.iter().filter(|t| t.status == "completed").count();
                let _ = writeln!(s, "{rail} ── {}  旧计划 {done}/{plan}", line(&o.title));
            }
            last = &n.objective_id;
            let time = clock(n.at);
            let task = tasks
                .iter()
                .position(|t| n.objective_id == goal.id && n.task_ids.contains(&t.id));
            let old_task = if n.objective_id != goal.id {
                self.feed
                    .objectives
                    .iter()
                    .find(|o| o.id == n.objective_id)
                    .and_then(|o| {
                        o.tasks
                            .iter()
                            .filter(|t| t.status != "cancelled")
                            .position(|t| n.task_ids.contains(&t.id))
                    })
            } else {
                None
            };
            let number = task
                .or(old_task)
                .map(|i| format!("{:02} ", i + 1))
                .unwrap_or_default();
            let lane = task.and_then(|i| lanes.iter().position(|k| *k == i));
            let active = !self.focus_tasks && self.cursor == i;
            let result_card = delivered
                && active
                && self.cursor == 0
                && n.kind == "result"
                && !self.raw_events
                && self.task.is_none()
                && !self.focus_tasks;
            let state_icon = match n.status.as_str() {
                "failed" | "blocked" | "needs_user" | "needs_review" => icon(&n.status),
                _ if n.kind == "decision" => "◇",
                _ => icon(&n.status),
            };
            if result_card && !self.open {
                if n.title != "已交付" && n.title != "已完成" {
                    let _ = writeln!(s, "● {}", line(&n.title));
                }
                if !n.detail.is_empty() {
                    let _ = writeln!(s, "● {}", line(&n.detail));
                }
                if !n.metric.is_empty() {
                    let _ = writeln!(s, "● {}", line(&n.metric));
                }
                for value in [&n.verification, &n.evidence] {
                    for part in value
                        .lines()
                        .flat_map(|v| v.split(" · "))
                        .filter(|v| !v.is_empty())
                    {
                        let tag = if part.starts_with('未') || part.starts_with("尚未") {
                            "×"
                        } else {
                            "┊"
                        };
                        let _ = writeln!(s, "{tag} {}", line(part));
                    }
                }
            } else {
                let _ = writeln!(
                    s,
                    "{}{} {} {number}{}\t{time}",
                    if linked.is_some() && i == self.cursor {
                        "╰─"
                    } else if linked.is_some() && i < self.cursor {
                        "│ "
                    } else {
                        "  "
                    },
                    if active { "›" } else { "│" },
                    track(lane, lanes.len(), state_icon),
                    line(&n.title)
                );
            }
            if active && !self.open && !result_card {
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
            } else if !active
                && let Some(detail) = [&n.detail, &n.verification, &n.metric, &n.evidence]
                    .into_iter()
                    .find(|v| !v.is_empty() && **v != n.title)
            {
                let _ = writeln!(s, "┊         {}", line(detail));
            }
            if active && !self.open && self.cursor == 0 {
                s.push_str(if self.raw_events {
                    "◆ 原始记录 · 最新在前\n"
                } else if delivered {
                    "◆ 关键进展 · 最新在前\n"
                } else {
                    "◆ 历史进展 · 最新在前\n"
                });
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
            s.push_str("\nSpace 筛选  Enter 展开  Tab 返回");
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
        if self.timeline_visible() && self.timeline.view == TimelineView::Discussion {
            return self.discussion_key(key, ctrl);
        }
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
                b.expand_completed = b.focus_tasks;
                b.open = false;
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') => {
                let down = matches!(key, KeyCode::Down | KeyCode::Char('j'));
                let len = if b.focus_tasks {
                    tasks.len()
                } else {
                    b.nodes().count()
                };
                if b.focus_tasks {
                    b.expand_completed = true;
                }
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
                b.expand_completed = true;
                let id = tasks.get(b.task_index).map(|t| t.id.clone());
                let next = id.filter(|id| Some(id) != b.task.as_ref());
                b.filter_task(next);
            }
            KeyCode::Enter if b.focus_tasks => {
                if obj.status == "needs_review"
                    || obj.status == "completed" && tasks.iter().all(|t| t.status == "completed")
                {
                    b.expand_completed = !b.expand_completed;
                } else if tasks.iter().filter(|t| running(&t.status)).count() > 4 {
                    b.expanded_tracks = !b.expanded_tracks;
                } else {
                    b.folded = !b.folded;
                }
            }
            KeyCode::Enter => b.open = !b.open,
            KeyCode::Home if !tasks.is_empty() => {
                b.focus_tasks = true;
                b.expand_completed = true;
                b.task_index = tasks
                    .iter()
                    .position(|t| t.status == "in_progress")
                    .unwrap_or(0);
                b.open = false;
            }
            KeyCode::End => {
                b.focus_tasks = false;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.focus_tasks => {
                b.focus_tasks = false;
                b.expand_completed = false;
            }
            KeyCode::Esc if b.open => b.open = false,
            KeyCode::Char('v')
                if !b.focus_tasks
                    && matches!(obj.status.as_str(), "completed" | "needs_review") =>
            {
                b.raw_events = !b.raw_events;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.raw_events => {
                b.raw_events = false;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Char('f') if !b.focus_tasks => {
                b.filter = (b.filter + 1) % 3;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.task.is_some() => b.filter_task(None),
            KeyCode::Esc if b.filter != 0 => {
                b.filter = 0;
                b.cursor = 0;
            }
            KeyCode::Esc if b.cursor > 0 => b.cursor = 0,
            KeyCode::Char('l')
                if tasks.iter().any(|t| intervention(&t.status))
                    || obj.status == "needs_review" =>
            {
                self.diff_pane_focus = false;
                return true;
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
        self.diff_pane_auto_scroll = true;
        true
    }
}
