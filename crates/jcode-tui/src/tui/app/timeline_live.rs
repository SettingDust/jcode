//! Both clients browse the same public node IDs. Read state stays local.
use super::App;
use crate::timeline_feed::{Feed, Node, needs_confirmation};
use std::collections::HashMap;

#[derive(Default, Clone, Copy, PartialEq)]
enum Level {
    #[default]
    Overview,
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
#[derive(Clone)]
struct Entry {
    attention: Option<&'static str>,
    delivery: Option<crate::timeline_feed::Delivery>,
    rank: u8,
    headline: Option<String>,
    overview_title: Option<String>,
    display_status: Option<&'static str>,
    summary: Option<String>,
    index: usize,
    level: &'static str,
    labels: String,
}
use crate::tui::TimelineView;
use crossterm::event::KeyCode;
use std::fmt::Write;
struct Reading {
    id: Option<String>,
    level: Level,
    filter: usize,
    open: bool,
    frozen: Option<Vec<(Node, Option<Entry>)>>,
    revision: u64,
}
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
    away: Option<(u64, i64)>,
    seen_live: bool,
    brief: String,
    review_id: Option<String>,
    before_filter: Option<Reading>,
    task_scroll: Option<(usize, bool)>,
    source_scroll: Option<(usize, bool)>,
    expanded_tracks: bool,
    show_completed: bool,
    folded_goals: std::collections::HashSet<String>,
    frozen: Option<Vec<(Node, Option<Entry>)>>,
    level: Level,
    projection: Option<Vec<Entry>>,
    other_task: Option<(String, String)>,
    pub(super) source: bool,
    pub(super) quote: Option<Node>,
    draft: String,
    supplement: String,
    frozen_revision: u64,
}
#[cfg(test)]
mod tests {
    use super::*;
    impl App {
        pub(crate) fn todo_panel_samples() -> Vec<(String, crate::tui::TimelineTasks)> {
            let sample_view = |b: &Browser| {
                let mut panel = None;
                (b.render_panel(&mut panel), panel.unwrap())
            };
            let mut b = sample();
            b.feed.objectives[0].tasks = [
                ("a", "pending"),
                ("b", "in_progress"),
                ("c", "needs_review"),
                ("d", "needs_user"),
            ]
            .into_iter()
            .map(|(id, status)| crate::timeline_feed::Task {
                id: id.into(),
                title: format!("任务{id}{}", "长标题".repeat(12)),
                status: status.into(),
                ..Default::default()
            })
            .collect();
            let mut samples = vec![sample_view(&b)];
            for key in [
                KeyCode::Char('p'),
                KeyCode::Char('z'),
                KeyCode::Tab,
                KeyCode::Esc,
                KeyCode::Char('z'),
            ] {
                assert!(b.task_panel_key(key));
                assert_eq!(b.task, None);
                assert_eq!(b.task_index, 2);
                samples.push(sample_view(&b));
            }
            samples
        }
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

    impl App {
        pub(crate) fn timeline_return_samples() -> [String; 3] {
            use chrono::TimeZone;
            let stamp = |h, m| {
                chrono::Local
                    .with_ymd_and_hms(2026, 12, 29, h, m, 0)
                    .single()
                    .unwrap()
                    .timestamp()
            };
            let mut b = sample();
            let mut f = b.feed.clone();
            f.revision = 4;
            f.objectives[0].tasks = (1..=11)
                .map(|i| crate::timeline_feed::Task {
                    id: i.to_string(),
                    title: format!("核对第 {i} 项时间线记录"),
                    status: if i == 11 { "pending" } else { "completed" }.into(),
                    ..Default::default()
                })
                .collect();
            f.nodes = [
                (
                    21,
                    20,
                    "decision",
                    "先清理重复输入",
                    "再调整摘要的生成规则。",
                ),
                (
                    21,
                    33,
                    "decision",
                    "缩短摘要，保留故障经过",
                    "正文平均从 201 字减至 97 字。",
                ),
                (
                    21,
                    59,
                    "result",
                    "摘要生成规则已更新",
                    "区分用户决定和委派工作。",
                ),
                (
                    22,
                    25,
                    "result",
                    "两端都能直接引用摘要",
                    "已有草稿会保留，引用后不会发送。",
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (h, m, k, t, d))| Node {
                id: i.to_string(),
                seq: i as u64 + 1,
                at: stamp(h, m),
                kind: k.into(),
                title: t.into(),
                metric: d.into(),
                objective_id: "o".into(),
                ..Default::default()
            })
            .collect();
            f.nodes[1].detail = "为什么不再缩短？".into();
            f.nodes[1].verification = "对照 12 个时段后发现，压到 91 字可能漏掉故障。".into();
            f.nodes[3].delivery=Some(serde_json::from_value(serde_json::json!({"scope":"本地","committed":true,"verified":true,"deployment":"not_deployed"})).unwrap());
            b.refresh(f);
            let overview = b.render();
            assert!(overview.contains("核对第 11 项时间线记录"));
            assert!(overview.contains("验证通过\t尚未部署"));
            b.away = Some((3, stamp(21, 59)));
            assert!(b.review_at(stamp(22, 25)));
            let review = b.render();
            assert_eq!(review.matches("尚未部署").count(), 1);
            assert_eq!(review.matches("已有草稿").count(), 1);
            b.brief.clear();
            b.review_id = None;
            assert!(!b.visibility(true));
            b.cursor = 2;
            b.open = true;
            [overview, review, b.render()]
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
    fn pointer_selection_preserves_open_only_on_same_node() {
        let mut b = sample();
        b.level = Level::Standard;
        b.reproject();
        assert!(b.select_index(1));
        assert_eq!(b.selected().unwrap().title, "result");
        b.open = true;
        assert!(b.select_index(1));
        assert!(b.open);
        assert!(!b.select_index(9));
        assert_eq!(b.cursor, 1);
        assert!(b.select_index(2));
        assert!(!b.open);
        b.source = true;
        assert!(!b.select_index(0));
        assert_eq!(b.cursor, 2);
    }
    #[test]
    fn work_keeps_original_goal() {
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
        b.reproject();
        let view = b.render();
        assert!(!view.contains("部署检查"), "{view}");
        b.feed.nodes[0].kind = "verification".into();
        b.reproject();
        assert!(b.render().contains("部署检查"));
        assert_eq!(view.matches("复测通过").count(), 1);
        assert_eq!(b.nodes().last().unwrap().detail, "复测通过");
    }
    #[test]
    fn todo_focus_survives_reorder_and_falls_back_without_evidence() {
        let mut b = sample();
        b.feed.objectives[0].tasks = [
            ("x", "cancelled"),
            ("a", "completed"),
            ("b", "blocked"),
            ("c", "waiting"),
        ]
        .into_iter()
        .map(|(id, status)| crate::timeline_feed::Task {
            id: id.into(),
            title: id.into(),
            status: status.into(),
            ..Default::default()
        })
        .collect();
        assert!(!b.render().contains("需要确认"));
        b.filter_task(Some("c".into()));
        assert!(b.task_panel_key(KeyCode::Tab));
        assert_eq!(b.task_index, 2);
        b.task_index = 0;
        let mut next = b.feed.clone();
        next.objectives[0].tasks.swap(1, 2);
        b.refresh(next);
        assert_eq!(b.task_index, 1);
        assert!(b.task_panel_key(KeyCode::Home));
        assert_eq!(b.task_index, 2);
        let mut next = b.feed.clone();
        next.objectives[0]
            .tasks
            .retain(|t| t.id == "a" || t.id == "x");
        b.refresh(next);
        assert!(b.task.is_none() && b.focus_tasks && b.task_index == 0);
        assert!(b.task_panel_key(KeyCode::Char('p')));
        assert!(b.render().contains("P 全部任务"));
        assert!(!b.render().contains(icon("completed")));
        let mut next = b.feed.clone();
        next.objectives[0].tasks.clear();
        next.objectives[0].status = "needs_review".into();
        b.refresh(next);
        assert!(!b.task_panel_key(KeyCode::Tab));
        assert!(b.render().contains("待确认") && !b.render().contains("P 全部任务"));
    }
    #[test]
    fn todo_summary_keeps_plan_numbers_and_filtered_task() {
        let mut b = sample();
        b.feed.objectives[0].tasks = [
            ("a", "completed"),
            ("b", "pending"),
            ("c", "in_progress"),
            ("d", "completed"),
        ]
        .into_iter()
        .map(|(id, status)| crate::timeline_feed::Task {
            id: id.into(),
            title: format!("任务{id}"),
            status: status.into(),
            ..Default::default()
        })
        .collect();
        for (id, at) in [("a", 20), ("d", 10)] {
            b.feed.nodes.push(Node {
                id: id.into(),
                objective_id: "o".into(),
                kind: "task".into(),
                status: "completed".into(),
                task_ids: vec![id.into()],
                at,
                ..Default::default()
            });
        }
        let rows = |b: &Browser| {
            b.render()
                .lines()
                .filter_map(|row| {
                    let title = row.split('\t').next().unwrap();
                    (title.starts_with(['·', '▸']) && title.contains(" 任务"))
                        .then(|| title.to_owned())
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&b),
            [
                "· \u{f192} 03 任务c",
                "· \u{eba4} 01 任务a",
                "· \u{eabc} 02 任务b"
            ]
        );
        b.expanded_tracks = true;
        assert!(b.render().contains("任务a\t完成"));
        assert_eq!(
            rows(&b),
            [
                "· \u{eba4} 01 任务a",
                "· \u{eabc} 02 任务b",
                "· \u{f192} 03 任务c",
                "· \u{eba4} 04 任务d"
            ]
        );
        b.filter_task(Some("d".into()));
        assert_eq!(
            rows(&b),
            [
                "· \u{f192} 03 任务c",
                "· \u{eba4} 01 任务a",
                "▸ \u{eba4} 04 任务d"
            ]
        );
        b.toggle_fold();
        assert_eq!(rows(&b), ["▸ \u{eba4} 04 任务d"]);
        b.toggle_fold();
        assert_eq!(rows(&b).len(), 3);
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
        b.feed.nodes[1].kind = "task".into();
        b.feed.nodes[1].status = "completed".into();
        b.feed.nodes[1].at = 1;
        let s = b.render();
        assert!(
            s.contains("任务摘要  15/15")
                && s.contains("P 全部任务")
                && !s.contains("任务14")
                && s.contains("时间线")
        );
        assert!(!s.contains("任务13"));
        b.cursor = 1;
        assert_eq!(
            s.split_once("时间线").unwrap().0,
            b.render().split_once("时间线").unwrap().0
        );
        assert!(b.task_panel_key(KeyCode::Char('p')));
        assert!(b.render().contains("任务13"));
        assert!(b.task_panel_key(KeyCode::Esc));
        assert!(!b.render().contains("任务14"));
        assert!(b.task_panel_key(KeyCode::Char('z')));
        assert!(b.render().contains("任务14"));
        b.cursor = 0;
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
        assert!(b.folded && b.render().contains("任务摘要  14/14"));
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
        assert!(b.browse_other(KeyCode::Char('g')));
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
    fn overview_only_shortens_collapsed_titles_and_respects_source_status() {
        let mut b = sample();
        b.reproject();
        let row = b.projection.as_mut().unwrap().first_mut().unwrap();
        row.level = "overview";
        row.headline = Some("原有完整标题".into());
        row.overview_title = Some("简短结论".into());
        row.display_status = Some("rolled_back");
        let index = row.index;
        assert!(b.render().contains("简短结论"));
        assert!(b.render().contains("\trolled_back\n"));
        b.feed.nodes[index].status = "failed".into();
        b.open = true;
        let opened = b.render();
        assert!(opened.contains("原有完整标题") && opened.contains("\tfailed\n"));
        b.open = false;
        b.level = Level::Standard;
        assert!(b.render().contains("原有完整标题"));
    }
    #[test]
    fn history_dates_follow_local_midnight_and_ignore_same_day_rows() {
        use chrono::TimeZone;
        let mut b = sample();
        let midnight = chrono::Local
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .earliest()
            .unwrap()
            .timestamp();
        for (node, offset) in b.feed.nodes.iter_mut().zip([-2, -1, 0]) {
            node.at = midnight + offset;
        }
        let text = b.render();
        assert_eq!(text.matches("─ 2025-12-31").count(), 1);
        assert!(!text.contains("─ 2026-01-01"));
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
    fn task_preview_prefers_linked_outcome_to_later_worker_status() {
        let mut b = sample();
        b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
            id: "a".into(),
            ..Default::default()
        });
        b.feed.nodes.clear();
        for (kind, title, at) in [
            ("result", "linked outcome", 1),
            ("delegation", "worker status", 2),
        ] {
            b.feed.nodes.push(Node {
                id: kind.into(),
                title: title.into(),
                at,
                kind: kind.into(),
                task_ids: vec!["a".into()],
                objective_id: b.feed.current.clone(),
                ..Default::default()
            });
        }
        b.focus_tasks = true;
        let text = b.render();
        let preview = text.split_once("关联工作预览").unwrap().1;
        assert!(preview.lines().nth(1).unwrap().contains("linked outcome"));
    }

    #[test]
    fn task_scope_keeps_all_linked_rows_across_levels() {
        let mut b = sample();
        b.feed.nodes[0].kind = "task".into();
        b.feed.nodes[1].objective_id = "other".into();
        b.reproject();
        b.filter_task(Some("a".into()));
        for level in [Level::Overview, Level::Standard, Level::Detail] {
            b.level = level;
            let rows: Vec<_> = b.nodes().map(|n| n.id.as_str()).collect();
            assert_eq!(rows.len(), 2);
            assert!(rows.contains(&"decision") && rows.contains(&"verification"));
        }
    }

    #[test]
    fn task_preview_keeps_frozen_reading() {
        let mut b = sample();
        b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
            id: "a".into(),
            ..Default::default()
        });
        b.feed.nodes[0].task_ids = vec!["a".into()];
        b.level = Level::Standard;
        b.open = true;
        b.freeze();
        let id = b.selected().unwrap().id.clone();
        b.focus_tasks = true;
        assert!(b.render().contains("关联工作预览"));
        assert!(b.task.is_none());
        b.filter_task(Some("a".into()));
        b.filter_task(None);
        assert!(b.level == Level::Standard && b.open && b.frozen.is_some());
        assert_eq!(b.selected().unwrap().id, id);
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
        assert!(
            text.contains("需要确认  0/6")
                && !text.contains("Squirrel")
                && text.contains("另有 4 项")
        );
        assert_eq!(text.matches("任务0").count(), 1);
        b.feed.objectives[0].tasks[0].status = "needs_review".into();
        assert!(b.render().contains("需要确认  0/6"));
        assert!(!text.contains("任务5") && !text.contains("session_"));
        b.expanded_tracks = true;
        let expanded = b.render();
        assert!(expanded.contains("任务5"));
        assert_eq!(expanded.matches("任务0").count(), 1);
        assert_eq!(expanded.matches("L 前往主对话").count(), 1);
    }
    #[test]
    fn detail_shows_prior_conclusions_without_extra_rows() {
        let mut b = sample();
        b.feed.nodes.last_mut().unwrap().history.push(Node {
            title: "先前失败".into(),
            ..Default::default()
        });
        assert!(!b.render().contains("先前失败"));
        b.open = true;
        assert!(b.render().contains("先前失败"));
        b.open = false;
        b.level = Level::Detail;
        assert!(b.render().contains("先前失败"));
        assert_eq!(b.nodes().count(), 3);
    }
    #[test]
    fn reading_keeps_original_body_until_released() {
        let mut b = sample();
        b.level = Level::Standard;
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
    fn reading_freezes_all_rows_across_feed_updates() {
        let mut b = sample();
        b.cursor = 1;
        b.level = Level::Standard;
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
        assert_eq!(b.selected().unwrap().title, "更新");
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
        assert!(s.contains("仅任务 01 · 1 项") && s.contains("▸ \u{eba4} 01"));
        b.feed.revision = 1;
        assert!(!b.visibility(true));
        b.visibility(false);
        b.feed.nodes.push(Node {
            id: "new".into(),
            objective_id: "o".into(),
            task_ids: vec!["t".into()],
            seq: 2,
            at: chrono::Local::now().timestamp(),
            kind: "decision".into(),
            title: "改用新坐标".into(),
            ..Default::default()
        });
        b.feed.revision = 2;
        b.reproject();
        let (_, start) = b.away.unwrap();
        assert!(b.review_at(start + 60));
        assert!(b.render().contains("改用新坐标"));
        assert!(s.contains("1/1") && s.contains("linked") && !s.contains("other"));
    }
    #[test]
    fn short_review_prioritizes_named_failure_and_preserves_source() {
        let mut b = sample();
        b.feed.revision = 3;
        for (i, n) in b.feed.nodes.iter_mut().enumerate() {
            n.seq = i as u64 + 1;
            n.at = 12 - i as i64;
        }
        let raw = "`timeline::view` 测试失败";
        b.feed.nodes[2].title = raw.into();
        b.feed.nodes[2].detail = "**待查** `case`".into();
        b.reproject();
        b.away = Some((0, 10));
        assert!(b.review_at(12));
        assert_eq!(b.review_id.as_deref(), Some("verification"));
        assert!(!b.brief.contains("分钟"));
        b.filter = 2;
        b.level = Level::Detail;
        assert_eq!(b.nodes().count(), 1);
        let display = b.render();
        assert!(display.contains("待查 case") && !display.contains(raw));
        b.open = true;
        b.freeze();
        b.feed.nodes[2].title = "新的检查".into();
        b.reproject();
        b.source = true;
        assert!(b.render().contains(raw));
    }
    #[test]
    fn review_counts_ordinary_work_but_skips_task_noise() {
        let mut b = sample();
        b.feed.revision = 3;
        for (i, n) in b.feed.nodes.iter_mut().enumerate() {
            n.seq = i as u64 + 1;
            n.at = 10 + i as i64;
            n.kind = ["task", "delegation", "progress"][i].into();
        }
        b.reproject();
        b.away = Some((0, 10));
        assert!(b.review_at(70));
        assert!(b.brief.contains("新增 1 条") && !b.brief.contains("查看变化"));
        assert!(b.review_id.is_none());
        b.feed.nodes[0].kind = "decision".into();
        b.reproject();
        b.away = Some((0, 10));
        assert!(b.review_at(70));
        assert!(b.brief.contains("2 项"));
        assert_eq!(b.review_id.as_deref(), Some("decision"));
    }
    #[test]
    fn timeline_ignores_evidence_backfill_and_rollback() {
        let mut b = sample();
        b.feed.revision = 3;
        b.feed.nodes[1].seq = 2;
        b.feed.nodes[1].at = 20;
        b.reproject();
        b.away = Some((2, 10));
        assert!(!b.review_at(30));
        b.feed.nodes[1].seq = 3;
        b.away = Some((2, 25));
        assert!(!b.review_at(30));
        b.away = Some((2, 10));
        assert!(!b.review_at(69));
        b.away = Some((2, 10));
        assert!(b.review_at(70));
        assert!(!b.review_at(71));
        let mut old = b.feed.clone();
        old.revision = 1;
        b.refresh(old);
        assert!(b.brief.is_empty());
    }
}
fn running(status: &str) -> bool {
    matches!(status, "in_progress" | "waiting")
}
fn clock(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}
fn task_status(t: &crate::timeline_feed::Task) -> &str {
    match t.status.as_str() {
        "completed" => "完成",
        "in_progress" if !t.owner.is_empty() => t
            .owner
            .strip_prefix("session_")
            .and_then(|s| s.split_once('_'))
            .map_or(t.owner.as_str(), |(name, _)| name),
        "in_progress" => "进行中",
        "waiting" => "等待中",
        "pending" => "待开始",
        "failed" => "失败",
        "blocked" => "受阻",
        "needs_review" => "待确认",
        "needs_user" => "需要你",
        _ => &t.status,
    }
}

fn icon(s: &str) -> &'static str {
    match s {
        "completed" => "\u{eba4}",
        "in_progress" => "\u{f192}",
        "waiting" => "\u{f4e3}",
        "blocked" => "⊘",
        status if needs_confirmation(status) => "\u{ea6c}",
        "failed" => "\u{ea87}",
        "pending" => "\u{eabc}",
        "cancelled" => "\u{ea76}",
        _ => "\u{f111}",
    }
}
fn delivery_row(delivery: &crate::timeline_feed::Delivery) -> String {
    let (scope, deployment) = delivery.label_parts();
    let mut row = line(&scope);
    if let Some(status) = deployment {
        row.push('\t');
        row.push_str(status);
    }
    row
}
fn line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
impl Browser {
    pub(super) fn visibility(&mut self, visible: bool) -> bool {
        if !visible {
            if self.seen_live && self.feed.revision > 0 {
                self.away
                    .get_or_insert_with(|| (self.feed.revision, chrono::Local::now().timestamp()));
            }
            return false;
        }
        self.seen_live = true;
        if self.frozen.is_some() || self.open || self.cursor > 0 || self.quote.is_some() {
            return false;
        }
        self.review_at(chrono::Local::now().timestamp())
    }
    fn review_at(&mut self, now: i64) -> bool {
        let Some((rev, start)) = self.away.take() else {
            return false;
        };
        let elapsed = now.saturating_sub(start);
        let mut count = 0;
        let best = self
            .scoped()
            .filter(|(e, n)| {
                n.seq > rev
                    && n.seq <= self.feed.revision
                    && (start..=now).contains(&n.at)
                    && !(e.rank == 3 && matches!(n.kind.as_str(), "task" | "delegation"))
            })
            .inspect(|_| count += 1)
            .filter(|(e, _)| {
                e.rank < 3
                    && (elapsed >= 60
                        || e.rank == 0
                        || e.attention == Some("recovery")
                        || (e.attention == Some("result")
                            && e.delivery.as_ref().is_some_and(|d| d.deployment.is_some())))
            })
            .min_by_key(|(e, n)| (e.rank, std::cmp::Reverse((n.at, n.seq))));
        let mut text = format!("◆ 离开期间  {} – {}\tEsc", clock(start), clock(now));
        let Some((entry, n)) = best else {
            if count == 0 || elapsed < 60 {
                return false;
            }
            self.review_id = None;
            self.brief = format!("{text}\n◆ 新增 {count} 条");
            return true;
        };
        let _ = write!(text, "\n◆ {count} 项工作有变化");
        if let Some(v) = n
            .history
            .iter()
            .filter(|v| v.at <= start)
            .max_by_key(|v| v.at)
        {
            let _ = write!(text, "\n─ 离开时 / {}\n│ {}", clock(v.at), line(&v.title));
        }
        let _ = write!(text, "\n◆ 现在 / {}", clock(n.at));
        if let Some(delivery) = &entry.delivery {
            let _ = write!(text, "\n◇ {}", delivery_row(delivery));
        }
        let headline = entry.headline.as_deref().unwrap_or(&n.title);
        let _ = write!(text, "\n› {}", line(headline));
        let summary = entry.summary.as_deref().unwrap_or(&n.detail);
        let summary = if summary.is_empty() {
            n.metric.as_str()
        } else {
            summary
        };
        if !summary.is_empty() && summary != headline {
            let _ = write!(text, "\n│ {}", line(summary));
        }
        let _ = write!(text, "\n◆ Enter 定位   Esc 关闭");
        if elapsed >= 60 {
            let _ = write!(text, "\t{} 分钟", elapsed / 60);
        }
        self.review_id = Some(n.id.clone());
        self.brief = text;
        true
    }
    fn release_at_latest(&mut self) {
        if !self.open && !self.focus_tasks && self.cursor == 0 {
            self.frozen = None;
        }
    }
    fn freeze(&mut self) {
        if self.frozen.is_none()
            && (self.open || self.cursor > 0 || self.source || self.quote.is_some())
        {
            let rows: Vec<_> = self
                .entries()
                .map(|(n, entry)| (n.clone(), entry.cloned()))
                .collect();
            if !rows.is_empty() {
                self.frozen_revision = self.feed.revision;
                self.frozen = Some(rows);
            }
        }
    }
    pub(super) fn refresh(&mut self, feed: Feed) {
        if feed.revision < self.feed.revision {
            self.away = None;
            self.brief.clear();
            self.review_id = None;
            self.before_filter = None;
            self.source = false;
            self.source_scroll = None;
            self.frozen = None;
            self.open = false;
            self.cursor = 0;
        }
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
            let seen_live = self.seen_live;
            let folded_goals = std::mem::take(&mut self.folded_goals);
            *self = Self {
                seen_live,
                frozen: self.frozen.take(),
                frozen_revision: self.frozen_revision,
                source: self.source,
                source_scroll: self.source_scroll,
                quote: self.quote.take(),
                draft: std::mem::take(&mut self.draft),
                supplement: std::mem::take(&mut self.supplement),
                cursor: self.cursor,
                folded: folded_goals.contains(&feed.current),
                level: self.level,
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
        self.show_completed &= !tasks.is_empty() && tasks.iter().all(|t| t.status == "completed");
        self.focus_tasks &= !tasks.is_empty();
        self.expanded_tracks &= !tasks.is_empty();
        self.task_index = self.task_position(if self.focus_tasks {
            focused.as_deref()
        } else {
            None
        });
        if !self.focus_tasks {
            self.task_scroll = None;
        }
        let pos = id.and_then(|id| self.nodes().position(|n| n.id == id));
        self.open = keep_open && pos.is_some();
        self.cursor = pos.unwrap_or(0);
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
        self.projection = Some(
            self.feed
                .projection()
                .into_iter()
                .filter_map(|row| {
                    let index = work.get(&row.id)?;
                    let mut labels = line(&row.labels.join("/"));
                    if let Some(origin) = row.origin {
                        if !labels.is_empty() {
                            labels.push(' ');
                        }
                        labels.push_str(&line(&origin));
                    }
                    Some(Entry {
                        rank: row.rank,
                        headline: row.headline,
                        overview_title: row.overview_title,
                        display_status: row.display_status,
                        summary: row.summary,
                        attention: row.attention,
                        delivery: row.delivery,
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
    fn scoped(&self) -> impl Iterator<Item = (&Entry, &Node)> {
        self.projection.iter().flatten().filter_map(|e| {
            let n = &self.feed.nodes[e.index];
            self.matches(n).then_some((e, n))
        })
    }
    fn matches(&self, n: &Node) -> bool {
        self.task
            .as_ref()
            .is_none_or(|t| n.objective_id == self.feed.current && n.task_ids.contains(t))
            && match self.filter {
                1 => {
                    matches!(n.kind.as_str(), "verification" | "result" | "decision")
                        || n.status == "completed"
                }
                2 => matches!(n.attention(), Some("action" | "failure")),
                _ => true,
            }
    }
    fn entries(&self) -> impl Iterator<Item = (&Node, Option<&Entry>)> {
        if let Some(rows) = &self.frozen {
            return rows
                .iter()
                .map(|(n, entry)| (n, entry.as_ref()))
                .collect::<Vec<_>>()
                .into_iter();
        }
        let rows: Vec<_> = if self.projection.is_some() {
            let mut rows: Vec<_> = self
                .scoped()
                .filter(|(e, _)| self.task.is_some() || self.level.includes(e.level))
                .map(|(e, n)| (n, Some(e)))
                .collect();
            if rows.is_empty()
                && self.level == Level::Overview
                && let Some((e, n)) = self.scoped().find(|(e, _)| e.level == "standard")
            {
                rows.push((n, Some(e)));
            }
            rows
        } else {
            // Directly populated browsers have not received a snapshot yet.
            let mut raw: Vec<_> = self
                .feed
                .nodes
                .iter()
                .rev()
                .filter(|n| self.matches(n))
                .map(|n| (n, None))
                .collect();
            raw.sort_by_key(|(n, _)| std::cmp::Reverse((n.at, n.seq)));
            raw
        };
        rows.into_iter()
    }
    pub(super) fn select_index(&mut self, index: usize) -> bool {
        if self.focus_tasks
            || self.quote.is_some()
            || self.source
            || self.other_task.is_some()
            || !self.brief.is_empty()
            || self.nodes().nth(index).is_none()
        {
            return false;
        }
        if self.cursor != index {
            self.cursor = index;
            self.open = false;
        }
        self.freeze();
        true
    }
    pub(super) fn selected(&self) -> Option<&Node> {
        self.nodes().nth(self.cursor)
    }
    fn task_position(&self, preview: Option<&str>) -> usize {
        let Some(goal) = self.feed.objective() else {
            return 0;
        };
        let position = |id: &str| {
            goal.tasks
                .iter()
                .filter(|t| t.status != "cancelled")
                .position(|t| t.id == id)
        };
        preview
            .and_then(position)
            .or_else(|| self.task.as_deref().and_then(position))
            .or_else(|| self.feed.todo_summary(goal).into_iter().find_map(position))
            .unwrap_or(0)
    }
    fn task_panel_key(&mut self, key: KeyCode) -> bool {
        if !self
            .feed
            .objective()
            .is_some_and(|goal| goal.tasks.iter().any(|t| t.status != "cancelled"))
        {
            return false;
        }
        match key {
            KeyCode::Char('p' | 'P') | KeyCode::Tab => {
                self.focus_tasks = !self.focus_tasks;
                if self.focus_tasks {
                    self.task_index = self.task_position(None);
                }
            }
            KeyCode::Home if self.focus_tasks => self.task_index = self.task_position(None),
            KeyCode::Char('z' | 'Z') => {
                self.focus_tasks = false;
                if self.feed.objective().is_some_and(|goal| {
                    goal.tasks
                        .iter()
                        .all(|t| matches!(t.status.as_str(), "completed" | "cancelled"))
                }) && self.task.is_none()
                {
                    self.show_completed = !self.show_completed;
                } else {
                    self.toggle_fold();
                }
            }
            KeyCode::Esc if self.focus_tasks => self.focus_tasks = false,
            _ => return false,
        }
        self.expanded_tracks = self.focus_tasks;
        true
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
        self.task_scroll = None;
        if self.task.is_none() && id.is_some() {
            self.before_filter = Some(Reading {
                id: self.selected().map(|n| n.id.clone()),
                level: self.level,
                filter: self.filter,
                open: self.open,
                frozen: self.frozen.take(),
                revision: self.frozen_revision,
            });
        }
        self.frozen = None;
        self.task = id;
        self.filter = 0;
        self.level = Level::Detail;
        self.expanded_tracks = false;
        self.focus_tasks = false;
        self.open = false;
        self.cursor = 0;
        if self.task.is_none()
            && let Some(saved) = self.before_filter.take()
        {
            self.level = saved.level;
            self.filter = saved.filter;
            self.frozen = saved.frozen;
            self.frozen_revision = saved.revision;
            let pos = self.nodes().position(|n| Some(&n.id) == saved.id.as_ref());
            self.open = saved.open && pos.is_some();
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
            .find(|(_, t)| needs_confirmation(&t.status))
        {
            let _ = writeln!(
                s,
                "! 其他目标待介入 · {} · {}\tG 查看",
                line(&o.title),
                line(&t.title)
            );
        } else if let Some(o) = self
            .feed
            .objectives
            .iter()
            .find(|o| o.id != self.feed.current && needs_confirmation(&o.status))
        {
            let _ = writeln!(s, "! 其他目标待介入 · {}\tL 主对话", line(&o.title));
        } else if let Some((o, _)) = self
            .other_tasks()
            .find(|(o, _)| Some(o.id.as_str()) == follow)
        {
            let _ = writeln!(s, "◆ {}\tG 查看任务", line(&o.title));
        }
    }
    fn browse_other(&mut self, key: KeyCode) -> bool {
        if self.other_task.is_none() && key != KeyCode::Char('g') {
            return false;
        }
        if self.other_task.is_some() && matches!(key, KeyCode::Esc | KeyCode::Char('g')) {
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
                .position(|(_, t)| needs_confirmation(&t.status))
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
    #[cfg(test)]
    pub(super) fn render(&self) -> String {
        self.render_panel(&mut None)
    }
    pub(super) fn render_panel(&self, panel: &mut Option<crate::tui::TimelineTasks>) -> String {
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
        let mut s = String::new();
        if let Some(n) = &self.quote {
            let _ = writeln!(
                s,
                "◆ 引用到主输入栏\t{}\n› {}\n│ {}\n─ Del 移除引用\n◆ 原有草稿\n│ {}\n◆ 补充内容\t可选\n│ {}\n× 加入草稿后可编辑，不会自动发送。\n× 追加后 F8 移除引用。",
                clock(n.at),
                line(&n.title),
                line(&n.detail),
                line(&self.draft),
                line(&self.supplement)
            );
            return s;
        }
        let Some(goal) = self.feed.objective() else {
            return "时间线\t概览\n│ 暂无对应进展".into();
        };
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
            status if needs_confirmation(status) => "待确认",
            _ => "进行中",
        };
        let _ = writeln!(s, "◆ {state}");
        if needs_confirmation(&goal.status) {
            s.push_str("! 待确认 · L 前往主对话反馈\n");
        }
        self.other_hint(&mut s);
        let selected = self.selected();
        if !tasks.is_empty() {
            let active = if self.focus_tasks {
                Some(self.task_index)
            } else {
                tasks.iter().position(|t| Some(&t.id) == self.task.as_ref())
            };
            let done = tasks.iter().filter(|t| t.status == "completed").count();
            let complete = done == tasks.len() && active.is_none();
            let collapsed = complete && !self.show_completed;
            let shown: Vec<usize> = if self.focus_tasks || self.expanded_tracks {
                (0..tasks.len()).collect()
            } else if collapsed {
                Vec::new()
            } else {
                let limit = if self.folded && !complete { 1 } else { 3 };
                let mut indices: Vec<_> = self
                    .feed
                    .todo_summary(goal)
                    .into_iter()
                    .filter_map(|id| tasks.iter().position(|t| t.id == id))
                    .take(limit)
                    .collect();
                if let Some(i) = active
                    && !indices.contains(&i)
                {
                    indices.truncate(limit - 1);
                    indices.push(i);
                }
                indices
            };
            let plan = crate::tui::TimelineTasks {
                first_line: s.lines().count(),
                done,
                total: tasks.len(),
                attention: goal.todo_attention(),
                picker: self.focus_tasks,
                folded: if complete { collapsed } else { self.folded },
                rows: shown
                    .iter()
                    .map(|&i| {
                        let t = tasks[i];
                        crate::tui::TimelineTaskRow {
                            label: format!("{} {:02} {}", icon(&t.status), i + 1, line(&t.title)),
                            status: if self.focus_tasks || self.expanded_tracks {
                                line(task_status(t))
                            } else {
                                String::new()
                            },
                            selected: Some(i) == active,
                            emphasized: t.status == "in_progress" || needs_confirmation(&t.status),
                        }
                    })
                    .collect(),
            };
            let _ = write!(s, "{plan}");
            *panel = Some(plan);
            let hidden = tasks
                .iter()
                .enumerate()
                .filter(|(i, t)| running(&t.status) && !shown.contains(i))
                .count();
            if hidden > 0 {
                let _ = writeln!(s, "◆ 另有 {hidden} 项并行\tP 全部任务");
            }
            for (i, t) in tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| needs_confirmation(&t.status) || t.status == "blocked")
            {
                if (self.focus_tasks || self.expanded_tracks) && !t.reason.is_empty() {
                    let _ = writeln!(s, "! {:02} {}", i + 1, line(&t.reason));
                }
            }
            if !needs_confirmation(&goal.status) && goal.todo_attention() {
                s.push_str("! L 前往主对话\n");
            }
        }
        if self.focus_tasks
            && let Some(t) = tasks.get(self.task_index)
        {
            s.push_str("◆ 关联工作预览\n");
            let linked = self
                .feed
                .displayed_nodes()
                .filter(|n| n.objective_id == goal.id && n.task_ids.contains(&t.id))
                .max_by_key(|n| {
                    (
                        !matches!(n.kind.as_str(), "task" | "delegation"),
                        n.at,
                        n.seq,
                    )
                });
            if let Some(n) = linked {
                let _ = writeln!(s, "› {}  {}", clock(n.at), line(&n.title));
                for text in [&n.detail, &n.metric, &n.verification]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .take(2)
                {
                    let _ = writeln!(s, "│ {}", line(text));
                }
            } else {
                s.push_str("│ 暂无对应进展\n");
            }
            s.push_str(if self.task.as_ref() == Some(&t.id) {
                "◆ Enter 清除筛选"
            } else {
                "◆ Enter 只看此任务"
            });
            s.push_str("\nSpace 筛选  Enter 筛选  Tab 返回\nR 摘要  Q 引用\n");
            return s;
        }
        if self.source
            && let Some(n) = selected
        {
            let _ = writeln!(
                s,
                "◆ 工作来源\tEsc 返回成果\n─ 公开进展原文\t{}\n› {}\n│ {}",
                clock(n.at),
                line(&n.title),
                line(&n.description())
            );
            for v in n.history.iter().rev() {
                let _ = writeln!(
                    s,
                    "◆ 较早的记录\t{}\n│ {}\n│ {}",
                    clock(v.at),
                    line(&v.title),
                    line(&v.description())
                );
            }
            return s;
        }
        let _ = writeln!(s, "时间线\t{}", self.level.name());
        if !self.brief.is_empty() {
            let _ = writeln!(s, "{}", self.brief);
        } else if let Some(text) = self
            .scoped()
            .find(|(_, n)| n.kind == "result" && n.objective_id == self.feed.current)
            .and_then(|(e, _)| e.delivery.as_ref())
        {
            let _ = writeln!(s, "◇ {}", delivery_row(text));
        }
        if let Some(i) = tasks.iter().position(|t| Some(&t.id) == self.task.as_ref()) {
            let _ = writeln!(
                s,
                "! 仅任务 {:02} · {} 项\tEsc 清除",
                i + 1,
                self.nodes().count()
            );
        } else if self.filter != 0 {
            let _ = writeln!(
                s,
                "! {}\tF 切换",
                if self.filter == 1 {
                    "结果"
                } else {
                    "需关注"
                }
            );
        }
        if self.frozen.is_some()
            && let Some(n) = selected
        {
            let updates = self
                .scoped()
                .filter(|(_, n)| n.seq > self.frozen_revision)
                .count();
            if updates > 0 {
                let _ = writeln!(s, "! 回看 · {}\t{updates} 项更新 ↑", clock(n.at));
            }
        }

        let mut entries = self.entries().peekable();
        if entries.peek().is_none() {
            s.push_str("│ 暂无对应进展\n");
        }
        let local_day = |at| {
            chrono::DateTime::from_timestamp(at, 0)
                .map(|d| d.with_timezone(&chrono::Local).date_naive())
        };
        let mut day = entries.peek().and_then(|(n, _)| local_day(n.at));
        let visible = entries
            .enumerate()
            .skip(self.cursor.saturating_sub(2))
            .take(15);
        for (i, (n, entry)) in visible {
            let labels = entry.map_or("", |e| e.labels.as_str());
            if !self.brief.is_empty() && self.review_id.as_ref() == Some(&n.id) {
                continue;
            }
            let active = !self.focus_tasks && self.cursor == i && self.brief.is_empty();
            let expanded = active && self.open;
            let title = entry
                .and_then(|e| {
                    if self.level == Level::Overview && !expanded && self.brief.is_empty() {
                        e.overview_title.as_ref().or(e.headline.as_ref())
                    } else {
                        e.headline.as_ref()
                    }
                })
                .unwrap_or(&n.title);
            let detail = entry.and_then(|e| e.summary.as_ref()).unwrap_or(&n.detail);
            if let Some(date) = local_day(n.at)
                && day != Some(date)
            {
                let _ = writeln!(s, "─ {date}");
                day = Some(date);
            }
            let status = if n.status.is_empty() {
                entry.and_then(|e| e.display_status).unwrap_or_default()
            } else {
                &n.status
            };
            let time = clock(n.at);

            let _ = writeln!(
                s,
                "{}\t{time}\t{}\t{}\t{}\t{}",
                if active { "▶" } else { "▷" },
                line(title),
                labels.replace('/', " "),
                if self.brief.is_empty() && !self.focus_tasks {
                    i.to_string()
                } else {
                    String::new()
                },
                line(status)
            );
            if i > 0 && !expanded && self.level == Level::Overview && self.brief.is_empty() {
                continue;
            }

            let mut seen = vec![title];
            let values = if self.level == Level::Standard && !expanded {
                [detail, &n.metric, &n.verification, &n.evidence]
            } else {
                [&n.metric, detail, &n.verification, &n.evidence]
            };
            for value in values {
                if value.is_empty() || seen.contains(&value) {
                    continue;
                }
                let _ = writeln!(
                    s,
                    "{} {}",
                    if expanded || (i == 0 && self.brief.is_empty()) {
                        "▿"
                    } else {
                        "▹"
                    },
                    line(value)
                );
                seen.push(value);
                if !expanded && seen.len() >= if i == 0 { 3 } else { 2 } {
                    break;
                }
            }
            if expanded || self.level == Level::Detail {
                for v in n.history.iter().rev() {
                    let _ = writeln!(s, "▪ {}  {}", clock(v.at), line(&v.title));
                    if expanded && !v.description().is_empty() {
                        let _ = writeln!(s, "▹ {}", line(&v.description()));
                    }
                }
            }
            if expanded {
                let _ = writeln!(s, "↵ Esc 收起    S 来源\tQ 引用");
            }
        }
        let _ = writeln!(s, "R 摘要  Q 引用");
        if self.focus_tasks {
            s.push_str("\nSpace 筛选  Enter 筛选  Tab 返回");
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
            if b.quote.is_some() {
                return false;
            }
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
        if b.quote.is_some() {
            match key {
                KeyCode::Enter => {
                    let node = b.quote.take().unwrap();
                    let text = std::mem::take(&mut b.supplement);
                    self.quote_node(&node, &text);
                }
                KeyCode::Esc | KeyCode::Delete => b.quote = None,
                KeyCode::Backspace => {
                    b.supplement.pop();
                }
                KeyCode::Char(c) => b.supplement.push(c),
                _ => return true,
            }
            self.refresh_todos_view_now();
            return true;
        }
        if matches!(key, KeyCode::Char('q' | 'Q'))
            && (!b.focus_tasks || self.journal.browsing())
            && b.other_task.is_none()
            && let Some(n) = self.journal.inline_quote(b)
        {
            b.quote = Some(n);
            b.draft = self.input.clone();
            self.refresh_todos_view_now();
            return true;
        }
        if self.journal.browsing() {
            return !matches!(key, KeyCode::Tab | KeyCode::PageUp | KeyCode::PageDown);
        }
        if b.source {
            if matches!(key, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('s')) {
                b.source = false;
                if let Some((pos, auto)) = b.source_scroll.take() {
                    self.diff_pane_scroll = pos;
                    self.diff_pane_auto_scroll = auto;
                }
                b.release_at_latest();
                self.refresh_todos_view_now();
            }
            return true;
        }
        if key == KeyCode::Char('s')
            && b.other_task.is_none()
            && !b.focus_tasks
            && b.selected().is_some()
        {
            b.source = true;
            b.source_scroll = Some((self.diff_pane_scroll, self.diff_pane_auto_scroll));
            self.diff_pane_scroll = 0;
            self.diff_pane_auto_scroll = true;
            b.freeze();
            self.refresh_todos_view_now();
            return true;
        }
        if !b.focus_tasks && !b.brief.is_empty() && matches!(key, KeyCode::Enter | KeyCode::Esc) {
            b.brief.clear();
            if let Some(id) = b.review_id.take()
                && key == KeyCode::Enter
            {
                b.frozen = None;
                let level = b.scoped().find(|(_, n)| n.id == id).map(|(e, _)| e.level);
                if let Some(level) = level
                    && !b.level.includes(level)
                {
                    b.level = if level == "standard" {
                        Level::Standard
                    } else {
                        Level::Detail
                    };
                }
                let pos = b.nodes().position(|n| n.id == id);
                b.cursor = pos.unwrap_or(0);
                b.open = pos.is_some();
            }
            self.refresh_todos_view_now();
            self.diff_pane_auto_scroll = true;
            return true;
        }
        if b.browse_other(key) {
            self.refresh_todos_view_now();
            self.diff_pane_scroll = 0;
            self.diff_pane_auto_scroll = true;
            return true;
        }
        let was_selecting = b.focus_tasks;
        if b.task_panel_key(key) {
            if b.focus_tasks {
                if !was_selecting {
                    b.task_scroll = Some((self.diff_pane_scroll, self.diff_pane_auto_scroll));
                }
                self.diff_pane_auto_scroll = true;
            } else if let Some((scroll, auto)) = b.task_scroll.take() {
                self.diff_pane_scroll = scroll;
                self.diff_pane_auto_scroll = auto;
            }
            self.refresh_todos_view_now();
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
                if !b.focus_tasks {
                    b.open = false;
                }
            }
            KeyCode::Char(' ') if b.focus_tasks => {
                let id = tasks.get(b.task_index).map(|t| t.id.clone());
                let next = id.filter(|id| Some(id) != b.task.as_ref());
                b.filter_task(next);
            }
            KeyCode::Enter if b.focus_tasks => {
                let id = tasks.get(b.task_index).map(|t| t.id.clone());
                b.filter_task(id.filter(|id| Some(id) != b.task.as_ref()));
            }
            KeyCode::Enter => b.open = !b.open,
            KeyCode::Home | KeyCode::End => {
                b.expanded_tracks = false;
                b.focus_tasks = false;
                b.cursor = 0;
                b.open = false;
            }
            KeyCode::Esc if b.open => b.open = false,
            KeyCode::Char('v' | 'V') | KeyCode::Left | KeyCode::Right if !b.focus_tasks => {
                let id = b.selected().map(|n| n.id.clone());
                b.frozen = None;
                b.level = if key == KeyCode::Left {
                    b.level.next().next()
                } else {
                    b.level.next()
                };
                let pos = b.nodes().position(|n| Some(&n.id) == id.as_ref());
                b.cursor = pos.unwrap_or(0);
                b.open = false;
            }
            KeyCode::Esc if b.task.is_some() => b.filter_task(None),
            KeyCode::Esc if b.cursor > 0 => b.cursor = 0,
            KeyCode::Char('f') if !b.focus_tasks => {
                b.filter = (b.filter + 1) % 3;
                b.cursor = 0;
                b.open = false;
            }

            KeyCode::Esc if b.filter != 0 => {
                b.filter = 0;
                b.cursor = 0;
            }

            KeyCode::Char('l') if b.feed.objectives.iter().any(|o| o.todo_attention()) => {
                self.diff_pane_focus = false;
                return true;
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
