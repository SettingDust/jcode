//! Both clients browse the same public node IDs. Read state stays local.
use super::App;
use crate::timeline_feed::{Feed, Node};
use crate::timeline_reports::Report;
use std::collections::HashMap;

#[derive(Default, Clone, Copy, PartialEq)]
enum Level {
    Overview,
    #[default]
    Standard,
    Detail,
}
impl Level {
    fn next(self) -> Self {
        match self {
            Self::Overview => Self::Standard,
            Self::Standard => Self::Detail,
            Self::Detail => Self::Overview,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Standard => "标准",
            Self::Detail => "详细",
        }
    }
    fn includes(self, level: &str) -> bool {
        self == Self::Detail
            || level == "overview"
            || (self == Self::Standard && level == "standard")
    }
}
struct Entry {
    summary: bool,
    index: usize,
    level: &'static str,
    labels: String,
}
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
    folded_goals: std::collections::HashSet<String>,
    frozen: Option<Vec<(Node, String)>>,
    level: Level,
    reports: Vec<Report>,
    projection: Option<Vec<Entry>>,
    other_task: Option<(String, String)>,
    summaries: Vec<Node>,
    period: u32,
}
#[cfg(test)]
mod tests {
    use super::*;
    impl App {
        pub(crate) fn timeline_level_samples(feed: Feed) -> [String; 3] {
            let mut browser = Browser::default();
            browser.refresh(feed);
            std::array::from_fn(|_| {
                let content = browser.render();
                browser.level = browser.level.next();
                content
            })
        }
    }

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
    fn adjacent_report_keeps_original_work_and_goal() {
        let mut b = sample();
        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "other".into(),
            title: "部署检查".into(),
            ..Default::default()
        });
        b.feed.nodes = vec![Node {
            id: "work".into(),
            kind: "result".into(),
            objective_id: "other".into(),
            title: "检查完成".into(),
            detail: "复测通过".into(),
            ..Default::default()
        }];
        let report: Report = serde_json::from_value(serde_json::json!({"id":"r","start":0,"end":900,"minutes":15,"model":"","text":"复测通过"})).unwrap();
        b.set_reports(
            vec![Node {
                id: "r".into(),
                kind: "report".into(),
                title: "复测通过".into(),
                ..Default::default()
            }],
            15,
            &[report],
        );
        let view = b.render();
        assert!(view.contains("部署检查"), "{view}");
        assert_eq!(view.matches("复测通过").count(), 1);
        assert_eq!(b.nodes().last().unwrap().detail, "复测通过");
        assert!(repeats_work(
            "复用主轮结束和压缩完成入口…",
            "复用主轮结束和压缩完成入口，只记录公开消息"
        ));
        assert!(repeats_work("检查完成 · 附加说明", "检查完成。"));
        assert!(!repeats_work("检查完成后失败", "检查完成"));
    }
    #[test]
    fn completed_plan_retains_fold_and_task_identity() {
        let mut b = sample();
        for i in 0..15 {
            b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
                id: i.to_string(),
                title: format!("任务{i}"),
                status: "completed".into(),
                phase: i + 1,
                ..Default::default()
            });
        }
        b.feed.nodes[1].task_ids = vec!["14".into()];
        b.feed.nodes[1].at = 1;
        let s = b.render();
        assert!(
            s.contains("⌄ Todo")
                && s.contains("100%")
                && s.contains("任务14")
                && s.contains("╭─")
                && s.contains("╰─")
        );
        b.filter_task(Some("14".into()));
        let mut f = b.feed.clone();
        f.objectives[0].tasks.remove(0);
        b.refresh(f);
        assert_eq!(b.task_index, 13);
        b.toggle_fold();
        let original = b.feed.clone();
        let mut other = original.clone();
        other.current = "new".into();
        b.refresh(other);
        assert!(!b.folded);
        b.refresh(original);
        assert!(b.render().contains("› Todo"));
    }
    #[test]
    fn review_and_tasks_without_nodes() {
        let mut b = sample();
        b.feed.nodes.remove(1);
        b.feed.nodes[1].detail = "已复核".into();
        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "follow-up:o".into(),
            title: "后续计划".into(),
            tasks: vec![crate::timeline_feed::Task {
                id: "p".into(),
                title: "人工核对".into(),
                status: "needs_user".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        b.feed.nodes.push(Node {
            objective_id: "follow-up:o".into(),
            kind: "task".into(),
            ..Default::default()
        });
        assert!(!b.render().contains("上一目标  后续计划"));
        b.level = Level::Detail;
        assert!(b.nodes().any(|n| n.objective_id == "follow-up:o"));
        assert!(!b.render().contains("上一目标 · 后续计划"));
        b.level = Level::Standard;
        let s = b.render();
        assert!(s.contains("其他目标待介入") && s.contains("已复核") && !s.contains("已交付"));
        b.filter = 1;
        assert!(b.browse_other(KeyCode::Char('p')));
        b.feed.objectives.insert(
            1,
            crate::timeline_feed::Objective {
                id: "old".into(),
                tasks: vec![crate::timeline_feed::Task::default()],
                ..Default::default()
            },
        );
        b.feed.objectives[2].tasks.insert(
            0,
            crate::timeline_feed::Task {
                status: "cancelled".into(),
                ..Default::default()
            },
        );
        assert!(b.render().contains("01 后续计划 · 人工核对\t需要你"));
        assert!(b.browse_other(KeyCode::Esc));
        assert_eq!(b.filter, 1);
        b.feed.objectives[0].status = "needs_review".into();
        let s = b.render();
        assert!(s.find("待确认").unwrap() < s.find("其他目标").unwrap());
    }
    #[test]
    fn delivery_without_tasks_preserves_both_events() {
        let mut b = sample();
        b.feed.nodes.pop();
        b.feed.nodes[0].at = 100;
        b.feed.nodes[1].at = 340;
        b.feed.nodes[1].evidence = "c119f97df".into();
        let text = b.render();
        assert!(text.contains("c119f97df") && !text.contains("Todo"));
        assert!(text.find("result").unwrap() < text.find("decision").unwrap());

        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "old".into(),
            title: "旧目标".into(),
            ..Default::default()
        });
        b.feed.nodes.push(Node {
            objective_id: "old".into(),
            title: "旧事件".into(),
            ..Default::default()
        });
        b.cursor = 0;
        assert!(b.render().contains("旧事件"));
        assert!(!b.render().contains("上一目标"));
    }
    #[test]
    fn session_order_uses_seconds_not_goal_or_kind() {
        let mut b = sample();
        b.feed.nodes[2].at = 4;
        b.feed.nodes.push(Node {
            at: 3,
            objective_id: "other".into(),
            title: "other".into(),
            ..Default::default()
        });
        assert_eq!(
            b.nodes().map(|n| n.title.as_str()).collect::<Vec<_>>(),
            ["verification", "other", "result", "decision"]
        );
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
    fn detail_shows_prior_conclusions_without_extra_rows() {
        let mut b = sample();
        b.feed.nodes.last_mut().unwrap().history.push(Node {
            title: "先前失败".into(),
            ..Default::default()
        });
        b.open = true;
        assert!(!b.render().contains("先前失败"));
        b.level = Level::Detail;
        assert!(b.render().contains("先前失败"));
        assert_eq!(b.nodes().count(), 3);
    }
    #[test]
    fn reading_keeps_original_body_until_released() {
        let mut b = sample();
        b.open = true;
        let mut next = b.feed.clone();
        next.nodes[2].title = "新版本".into();
        next.nodes[2].seq = 10;
        b.refresh(next.clone());
        b.refresh(next);
        assert_eq!(b.selected().unwrap().title, "verification");
        assert!(!b.render().contains("新版本"));
        b.frozen = None;
        assert_eq!(b.selected().unwrap().title, "新版本");
    }
    #[test]
    fn reading_freezes_all_rows_across_reports_and_feed_updates() {
        let mut b = sample();
        b.cursor = 1;
        let report: Report = serde_json::from_value(
            serde_json::json!({"id":"r","start":0,"end":900,"minutes":15,"model":"","text":"摘要"}),
        )
        .unwrap();
        b.set_reports(
            vec![Node {
                id: "r".into(),
                kind: "report".into(),
                title: "摘要".into(),
                ..Default::default()
            }],
            15,
            &[report],
        );
        let mut next = b.feed.clone();
        next.nodes[0].title = "更新".into();
        next.nodes[0].at = 10;
        b.refresh(next);
        assert_eq!(
            b.nodes().map(|n| n.title.as_str()).collect::<Vec<_>>(),
            ["verification", "result", "decision"]
        );
        b.cursor = 2;
        assert_eq!(b.selected().unwrap().title, "decision");
        b.cursor = 0;
        b.release_at_latest();
        assert_eq!(b.selected().unwrap().title, "摘要");
        assert!(b.nodes().any(|n| n.title == "更新"));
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
        _ => "\u{f111}",
    }
}
fn track(lane: Option<usize>, count: usize, glyph: &str) -> String {
    let Some(index) = lane.filter(|&i| i < 4) else {
        return glyph.to_owned();
    };
    let trailing = count.min(4).saturating_sub(index + 1);
    format!("{}{glyph}{}", "│ ".repeat(index), " │".repeat(trailing))
}
// Compare the visible preview only. An expanded report always keeps its source text.
fn repeats_work(preview: &str, title: &str) -> bool {
    let preview = line(preview);
    let title = line(title);
    let punctuation = ['。', '.', '！', '!'];
    let title = title.trim_end_matches(punctuation);
    if title.is_empty() {
        return false;
    }
    let first = preview
        .split_once(" · ")
        .map_or(preview.as_str(), |(head, _)| head);
    first.trim_end_matches(punctuation) == title
        || first
            .strip_suffix('…')
            .is_some_and(|part| part.chars().count() >= 12 && title.starts_with(part))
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
    fn release_at_latest(&mut self) {
        if !self.open && self.cursor == 0 {
            self.frozen = None;
        }
    }
    fn freeze(&mut self) {
        if self.frozen.is_none() && (self.open || self.cursor > 0) && !self.focus_tasks {
            let rows: Vec<_> = self
                .entries()
                .map(|(n, labels)| (n.clone(), labels.to_owned()))
                .collect();
            if !rows.is_empty() {
                self.frozen = Some(rows);
            }
        }
    }
    pub(super) fn refresh(&mut self, feed: Feed) {
        self.freeze();
        let id = self
            .selected()
            .filter(|_| self.open || self.cursor != 0)
            .map(|n| n.id.clone());
        let keep_open = self.open;
        let focused = self
            .feed
            .objective()
            .and_then(|o| {
                o.tasks
                    .iter()
                    .filter(|t| t.status != "cancelled")
                    .nth(self.task_index)
            })
            .map(|t| t.id.clone());
        if feed.current != self.feed.current {
            let away = self.away;
            let folded_goals = std::mem::take(&mut self.folded_goals);
            *self = Self {
                frozen: self.frozen.take(),
                cursor: self.cursor,
                folded: folded_goals.contains(&feed.current),
                summaries: std::mem::take(&mut self.summaries),
                level: self.level,
                reports: std::mem::take(&mut self.reports),
                period: self.period,
                folded_goals,
                away,
                ..Default::default()
            };
        }
        self.feed = feed;
        self.reproject();
        if let Some((oid, tid)) = &self.other_task
            && !self
                .other_tasks()
                .any(|(o, t)| &o.id == oid && &t.id == tid)
        {
            self.other_task = None;
        }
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
        let target = if self.focus_tasks {
            focused.as_ref()
        } else {
            self.task.as_ref()
        };
        self.task_index = tasks
            .iter()
            .position(|t| Some(&t.id) == target)
            .or_else(|| tasks.iter().position(|t| intervention(&t.status)))
            .or_else(|| tasks.iter().position(|t| t.status == "in_progress"))
            .unwrap_or(0);
        self.focus_tasks &= !tasks.is_empty();
        let pos = id.and_then(|id| self.nodes().position(|n| n.id == id));
        self.open = keep_open && pos.is_some();
        self.cursor = pos.unwrap_or(0);
    }
    pub(super) fn set_reports(&mut self, reports: Vec<Node>, period: u32, source: &[Report]) {
        let id = self
            .selected()
            .filter(|_| self.open || self.cursor > 0)
            .map(|n| n.id.clone());
        self.freeze();
        self.summaries = reports;
        self.period = period;
        self.reports = source
            .iter()
            .filter(|r| r.minutes == period)
            .cloned()
            .collect();
        self.reproject();
        let pos = id.and_then(|id| self.nodes().position(|n| n.id == id));
        self.cursor = pos.unwrap_or(0);
        self.open &= pos.is_some();
    }
    fn reproject(&mut self) {
        let index = |nodes: &[Node]| {
            nodes
                .iter()
                .enumerate()
                .map(|(i, n)| (n.id.clone(), i))
                .collect::<HashMap<_, _>>()
        };
        let work = index(&self.feed.nodes);
        let summaries = index(&self.summaries);
        self.projection = Some(
            self.feed
                .projection(&self.reports)
                .into_iter()
                .filter_map(|row| {
                    let summary = row.kind == "summary";
                    let index = if summary {
                        summaries.get(&row.id)
                    } else {
                        work.get(&row.id)
                    }?;
                    let mut labels = line(&row.labels.join("/"));
                    if !summary && labels.is_empty() {
                        let node = &self.feed.nodes[*index];
                        if node.task_ids.is_empty()
                            && !node.objective_id.is_empty()
                            && node.objective_id != self.feed.current
                        {
                            let name = self
                                .feed
                                .objectives
                                .iter()
                                .find(|o| o.id == node.objective_id)
                                .map(|o| o.title.as_str())
                                .filter(|s| !matches!(s.trim(), "" | "当前目标"))
                                .unwrap_or("其他目标");
                            labels = jcode_tui_render::truncate_line_with_ellipsis_to_width(
                                &ratatui::text::Line::from(line(name)),
                                10,
                            )
                            .to_string();
                        }
                    }
                    Some(Entry {
                        summary,
                        index: *index,
                        level: row.level,
                        labels,
                    })
                })
                .collect(),
        );
    }
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.entries().map(|(node, _)| node)
    }
    fn entries(&self) -> impl Iterator<Item = (&Node, &str)> {
        if let Some(rows) = &self.frozen {
            return rows
                .iter()
                .map(|(n, labels)| (n, labels.as_str()))
                .collect::<Vec<_>>()
                .into_iter();
        }
        let matches = |n: &Node| {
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
        let rows: Vec<(&Node, &str)> = if let Some(entries) = &self.projection {
            entries
                .iter()
                .filter(|e| self.level.includes(e.level))
                .filter_map(|e| {
                    let n = if e.summary {
                        &self.summaries[e.index]
                    } else {
                        &self.feed.nodes[e.index]
                    };
                    matches(n).then_some((n, e.labels.as_str()))
                })
                .collect()
        } else {
            // Directly populated browsers have not received a snapshot yet.
            let mut raw: Vec<_> = self
                .feed
                .nodes
                .iter()
                .rev()
                .filter(|n| matches(n))
                .map(|n| (n, ""))
                .collect();
            raw.sort_by_key(|(n, _)| std::cmp::Reverse((n.at, n.seq)));
            raw
        };
        rows.into_iter()
    }
    pub(super) fn selected(&self) -> Option<&Node> {
        self.nodes().nth(self.cursor)
    }
    fn toggle_fold(&mut self) {
        self.folded = !self.folded;
        if self.folded {
            self.folded_goals.insert(self.feed.current.clone());
        } else {
            self.folded_goals.remove(&self.feed.current);
        }
    }
    fn filter_task(&mut self, id: Option<String>) {
        if self.task.is_none() && id.is_some() {
            self.before_filter = self.selected().map(|n| n.id.clone());
        }
        self.frozen = None;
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
    // Cursor zero remains the result for End, discussion and references.

    fn follow_up_id(&self) -> Option<&str> {
        let prefix = format!("follow-up:{}", self.feed.current);
        self.feed
            .objectives
            .iter()
            .find(|o| {
                o.title == "后续计划"
                    && o.id
                        .strip_prefix(&prefix)
                        .is_some_and(|suffix| suffix.chars().all(|c| c == '_'))
            })
            .map(|o| o.id.as_str())
    }
    fn other_tasks(
        &self,
    ) -> impl Iterator<
        Item = (
            &crate::timeline_feed::Objective,
            &crate::timeline_feed::Task,
        ),
    > {
        self.feed
            .objectives
            .iter()
            .filter(|o| o.id != self.feed.current)
            .flat_map(|o| {
                o.tasks
                    .iter()
                    .filter(|t| t.status != "cancelled")
                    .map(move |t| (o, t))
            })
    }
    fn other_hint(&self, s: &mut String) {
        let follow = self.follow_up_id();
        if let Some((o, t)) = self
            .other_tasks()
            .find(|(o, t)| intervention(&t.status) || o.status == "needs_review")
        {
            let _ = writeln!(
                s,
                "! 其他目标待介入 · {} · {}\tP 查看",
                line(&o.title),
                line(&t.title)
            );
        } else if let Some(o) = self
            .feed
            .objectives
            .iter()
            .find(|o| o.id != self.feed.current && intervention(&o.status))
        {
            let _ = writeln!(s, "! 其他目标待介入 · {}\tL 主对话", line(&o.title));
        } else if let Some((o, _)) = self
            .other_tasks()
            .find(|(o, _)| Some(o.id.as_str()) == follow)
        {
            let _ = writeln!(s, "◆ {}\tP 查看任务", line(&o.title));
        }
    }
    fn browse_other(&mut self, key: KeyCode) -> bool {
        if self.other_task.is_none() && key != KeyCode::Char('p') {
            return false;
        }
        if self.other_task.is_some() && matches!(key, KeyCode::Esc | KeyCode::Char('p')) {
            self.other_task = None;
            return true;
        }
        let tasks = self.other_tasks().collect::<Vec<_>>();
        if tasks.is_empty() {
            return false;
        }
        let index = if let Some((oid, tid)) = &self.other_task {
            let pos = tasks
                .iter()
                .position(|(o, t)| &o.id == oid && &t.id == tid)
                .unwrap_or(0);
            match key {
                KeyCode::Down | KeyCode::Char('j') => (pos + 1).min(tasks.len() - 1),
                KeyCode::Up | KeyCode::Char('k') => pos.saturating_sub(1),
                KeyCode::Home => 0,
                KeyCode::End => tasks.len() - 1,
                KeyCode::Char('l') => return false,
                _ => return true,
            }
        } else {
            let follow = self.follow_up_id();
            tasks
                .iter()
                .position(|(o, t)| intervention(&t.status) || o.status == "needs_review")
                .or_else(|| {
                    tasks
                        .iter()
                        .position(|(o, _)| Some(o.id.as_str()) == follow)
                })
                .unwrap_or(0)
        };
        let (o, t) = tasks[index];
        self.other_task = Some((o.id.clone(), t.id.clone()));
        true
    }
    pub(super) fn resume_if_latest(&mut self) {
        self.open = false;
        self.release_at_latest();
    }
    pub(super) fn resume_latest(&mut self) {
        self.cursor = 0;
        self.focus_tasks = false;
        self.resume_if_latest();
    }
    #[cfg(test)]
    pub fn render(&self) -> String {
        self.render_inline(None)
    }
    pub(super) fn render_inline(&self, inline: Option<&str>) -> String {
        if let Some((oid, tid)) = &self.other_task {
            let mut s = String::from("◆ 其他目标任务\tEsc 返回\n");
            for o in self
                .feed
                .objectives
                .iter()
                .filter(|o| o.id != self.feed.current)
            {
                for (i, t) in o
                    .tasks
                    .iter()
                    .filter(|t| t.status != "cancelled")
                    .enumerate()
                {
                    let selected = &o.id == oid && &t.id == tid;
                    let _ = writeln!(
                        s,
                        "  {} {} {:02} {} · {}\t{}",
                        if selected { "›" } else { "│" },
                        icon(&t.status),
                        i + 1,
                        line(&o.title),
                        line(&t.title),
                        match t.status.as_str() {
                            "completed" => "已完成",
                            "pending" => "待开始",
                            "in_progress" => "进行中",
                            "waiting" => "等待中",
                            "failed" => "失败",
                            "blocked" => "受阻",
                            "needs_review" => "待确认",
                            "needs_user" => "需要你",
                            _ => "未标注",
                        }
                    );
                    if selected {
                        let _ = writeln!(s, "│ {}\n│ {}", line(&t.title), line(&t.reason));
                    }
                }
            }
            return s;
        }
        let Some(goal) = self.feed.objective() else {
            return String::new();
        };

        let mut s = String::new();
        let tasks = goal
            .tasks
            .iter()
            .filter(|t| t.status != "cancelled")
            .collect::<Vec<_>>();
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
        if goal.status == "needs_review" {
            s.push_str("! 待确认 · L 前往主对话反馈\n");
        }
        if !self.brief.is_empty() {
            let _ = writeln!(s, "{}", self.brief);
        }
        self.other_hint(&mut s);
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
        let compact = self.folded && (delivered || goal.status == "needs_review");

        let lanes = tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| running(&t.status))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let parallel = lanes.len() > 1;
        let active_index = if self.focus_tasks {
            self.task_index
        } else {
            tasks
                .iter()
                .position(|t| Some(&t.id) == self.task.as_ref())
                .or_else(|| {
                    selected
                        .filter(|_| !history)
                        .and_then(|n| tasks.iter().position(|t| n.task_ids.contains(&t.id)))
                })
                .unwrap_or(self.task_index)
        };
        let start = active_index
            .saturating_sub(4)
            .min(tasks.len().saturating_sub(6));
        let linked = selected
            .filter(|n| !history && !compact && n.objective_id == goal.id)
            .and_then(|n| {
                tasks
                    .iter()
                    .enumerate()
                    .find(|(i, t)| *i == active_index && n.task_ids.contains(&t.id))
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
            if !history && tasks.len() > 12 {
                let filled = done * 24 / tasks.len();
                let _ = writeln!(
                    s,
                    "{} {}{}\t{}%",
                    if delivered { "●" } else { "×" },
                    "━".repeat(filled),
                    "─".repeat(24 - filled),
                    done * 100 / tasks.len()
                );
            }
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
            if compact {
                let summary = if phases.len() > 4 {
                    format!("共 {} 个阶段", phases.len())
                } else {
                    phases
                        .keys()
                        .map(|p| format!("阶段 {p:02}"))
                        .collect::<Vec<_>>()
                        .join("  /  ")
                };
                let _ = writeln!(s, "× {summary}");
            } else {
                let mut previous = None;
                for (i, t) in tasks.iter().enumerate() {
                    let current = active_index == i;
                    let rail = match linked {
                        Some(k) if k == i => "╭─",
                        Some(k) if k < i => "│ ",
                        _ => "  ",
                    };
                    let (done, total) = phases[&t.phase];
                    let collapsed = done == total
                        && !delivered
                        && goal.status != "needs_review"
                        && tasks[active_index].phase != t.phase
                        && linked.is_none_or(|k| tasks[k].phase != t.phase);
                    if tasks.len() > 12 && !(start..start + 6).contains(&i) && !lanes.contains(&i) {
                        continue;
                    }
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
                    .filter(|&&index| index != active_index)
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
        } else if delivered && selected.is_some_and(|n| n.kind == "result") {
            "时间线 · 已交付".into()
        } else if delivered && selected.is_some_and(|n| n.kind == "verification") {
            "时间线 · 最近验收".into()
        } else if delivered {
            "时间线 · 已完成".into()
        } else if goal.status == "needs_review" {
            "时间线 · 待确认".into()
        } else if let Some(k) = linked {
            format!("时间线 · {}", line(&tasks[k].title))
        } else if parallel {
            format!("时间线 · {} 项并行", lanes.len())
        } else {
            "时间线 · 实时".into()
        };
        let _ = writeln!(
            s,
            "{} {heading}  V {}",
            if linked.is_some() { "│" } else { "─" },
            self.level.name()
        );
        let mut minute = None;
        if self.nodes().next().is_none() {
            s.push_str("│ 暂无对应进展\n");
        }
        let visible: Vec<_> = self
            .entries()
            .enumerate()
            .skip(self.cursor.saturating_sub(2))
            .take(15)
            .collect();
        for (pos, &(i, (n, labels))) in visible.iter().enumerate() {
            let adjacent = |report: bool, value: &str| {
                [pos.checked_sub(1), Some(pos + 1)]
                    .into_iter()
                    .flatten()
                    .filter_map(|j| visible.get(j))
                    .any(|(_, (other, _))| {
                        if report {
                            other.kind == "report" && line(&other.title) == line(value)
                        } else {
                            other.kind != "report" && repeats_work(value, &other.title)
                        }
                    })
            };
            let active = !self.focus_tasks && self.cursor == i;
            if n.kind == "report" {
                let _ = writeln!(
                    s,
                    "  {} ◇ 摘要 {}",
                    if active { "›" } else { "│" },
                    line(&n.metric)
                );
                if active && let Some(detail) = inline {
                    let _ = writeln!(s, "{detail}");
                } else if !adjacent(false, &n.title) {
                    let _ = writeln!(s, "│ {}", line(&n.title));
                }
                continue;
            }
            let time = if minute.replace(n.at.div_euclid(60)) == Some(n.at.div_euclid(60)) {
                String::new()
            } else {
                clock(n.at)
            };

            let task = linked.filter(|_| i == self.cursor).or_else(|| {
                tasks
                    .iter()
                    .position(|t| n.objective_id == goal.id && n.task_ids.contains(&t.id))
            });

            let lane = task.and_then(|i| lanes.iter().position(|k| *k == i));
            let state_icon = match n.status.as_str() {
                "failed" | "blocked" | "needs_user" | "needs_review" => icon(&n.status),
                _ if n.kind == "decision" => "◇",
                _ => icon(&n.status),
            };

            let _ = writeln!(
                s,
                "{}{} {} {}\t{}",
                if linked.is_some() && i == self.cursor {
                    "╰─"
                } else if linked.is_some() && i < self.cursor {
                    "│ "
                } else {
                    "  "
                },
                if active { "›" } else { "│" },
                track(lane, lanes.len(), state_icon),
                line(&n.title),
                format!("{time} {labels}").trim()
            );
            if active && let Some(detail) = inline {
                let _ = writeln!(s, "{detail}");
                continue;
            }
            if active && !self.open {
                for (prefix, value) in [
                    ("◉", &n.metric),
                    ("│", &n.detail),
                    ("◉", &n.verification),
                    ("┊", &n.evidence),
                ] {
                    if !value.is_empty() && value != &n.title && !adjacent(true, value) {
                        let _ = writeln!(s, "{prefix} {}", line(value));
                    }
                }
            } else if !active
                && let Some(detail) = [&n.detail, &n.verification, &n.metric, &n.evidence]
                    .into_iter()
                    .find(|v| !v.is_empty() && **v != n.title && !adjacent(true, v))
            {
                let _ = writeln!(s, "┊         {}", line(detail));
            }
            if active && !self.open && self.cursor == 0 {
                s.push_str(if self.level == Level::Detail {
                    "◆ 详细记录 · 最新在前\n"
                } else if delivered {
                    "◆ 关键进展 · 最新在前\n"
                } else {
                    "◆ 历史进展 · 最新在前\n"
                });
            }
            if active && self.open {
                if self.level == Level::Detail {
                    for version in n.history.iter().rev() {
                        let _ = writeln!(s, "│ {} · {}", clock(version.at), line(&version.title));
                        if !version.description().is_empty() {
                            let _ = writeln!(s, "┊ {}", line(&version.description()));
                        }
                    }
                }
                let _ = writeln!(
                    s,
                    "  {} · {}\n{}\nD 讨论   Ctrl+R 引用",
                    n.id,
                    n.kind,
                    n.description()
                );
            }
        }
        let _ = writeln!(s, "× R 摘要周期 · {} 分钟", self.period.max(15));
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
        if ctrl {
            if !b.focus_tasks
                && b.other_task.is_none()
                && key == KeyCode::Char('r')
                && let Some(node) = self.journal.inline_quote(b)
            {
                self.quote_node(&node, "");
                return true;
            }
            return false;
        }
        b.brief.clear();
        if b.browse_other(key) {
            self.refresh_todos_view_now();
            self.diff_pane_scroll = 0;
            self.diff_pane_auto_scroll = true;
            return true;
        }
        let Some(obj) = b.feed.objective() else {
            return false;
        };
        let tasks = obj
            .tasks
            .iter()
            .filter(|t| t.status != "cancelled")
            .collect::<Vec<_>>();
        match key {
            KeyCode::Tab if !tasks.is_empty() => {
                b.focus_tasks = !b.focus_tasks;
                if b.focus_tasks {
                    let selected = b.selected();
                    if let Some(i) = tasks
                        .iter()
                        .position(|t| Some(&t.id) == b.task.as_ref())
                        .or_else(|| {
                            tasks.iter().position(|t| {
                                selected.is_some_and(|n| {
                                    n.objective_id == obj.id && n.task_ids.contains(&t.id)
                                })
                            })
                        })
                    {
                        b.task_index = i;
                    }
                }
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
                let id = tasks.get(b.task_index).map(|t| t.id.clone());
                let next = id.filter(|id| Some(id) != b.task.as_ref());
                b.filter_task(next);
            }
            KeyCode::Enter if b.focus_tasks => {
                if !matches!(obj.status.as_str(), "completed" | "needs_review")
                    && tasks.iter().filter(|t| running(&t.status)).count() > 4
                {
                    b.expanded_tracks = !b.expanded_tracks;
                } else {
                    b.toggle_fold();
                }
            }
            KeyCode::Enter => b.open = !b.open,
            KeyCode::Home if !tasks.is_empty() => {
                b.focus_tasks = true;

                b.cursor = 0;
                b.task_index = tasks
                    .iter()
                    .position(|t| Some(&t.id) == b.task.as_ref())
                    .or_else(|| tasks.iter().position(|t| intervention(&t.status)))
                    .or_else(|| tasks.iter().position(|t| t.status == "in_progress"))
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
            }
            KeyCode::Esc if b.open => b.open = false,
            KeyCode::Char('v' | 'V') if !b.focus_tasks => {
                b.level = b.level.next();
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.cursor > 0 => b.cursor = 0,
            KeyCode::Esc if b.level != Level::Standard => {
                b.level = Level::Standard;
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

            KeyCode::Char('l')
                if tasks.iter().any(|t| intervention(&t.status))
                    || obj.status == "needs_review"
                    || b.feed.objectives.iter().any(|o| {
                        intervention(&o.status) || o.tasks.iter().any(|t| intervention(&t.status))
                    }) =>
            {
                self.diff_pane_focus = false;
                return true;
            }
            KeyCode::Char('r' | 'R') => {
                self.journal.cycle_inline(b);
            }
            KeyCode::Char('d') if !b.focus_tasks => {
                let Some(id) = self.journal.inline_target(b) else {
                    return false;
                };
                let cmd = format!("discuss {id}");
                return self.journal_command(&cmd);
            }
            _ => return false,
        }
        b.release_at_latest();
        self.refresh_todos_view_now();
        self.diff_pane_scroll = 0;
        self.diff_pane_auto_scroll = true;
        true
    }
}
