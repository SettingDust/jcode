//! Per-client report scheduler and node conversation. Dropping the per-session
//! receiver on /clear also isolates replies that arrive after a session switch.
use super::App;
use crate::tui::TimelineView;
use crate::{timeline_discussion as discussion, timeline_reports as reports};
use reports::Report;
use std::{
    fmt::Write,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

type ReportResult = Result<(Vec<Report>, Option<i64>), String>;
type Reply = (Vec<discussion::Comment>, Option<String>);
#[derive(Default)]
pub(super) struct Journal {
    session: String,
    feed_read: Option<Receiver<(crate::timeline_feed::Feed, Option<serde_json::Value>)>>,
    feed_checked: Option<Instant>,
    model: String,
    reports: Vec<Report>,
    filter: Option<u32>,
    anchor: Option<i64>,
    reading: Option<String>,
    parents: Vec<(String, usize)>,
    source: usize,
    source_node: Option<String>,
    settings: bool,
    raw: bool,
    tick: Option<Receiver<ReportResult>>,
    checked: Option<Instant>,
    was_active: bool,
    due: Option<i64>,

    report_error: Option<String>,
    thread: String,
    title: String,
    comments: Vec<discussion::Comment>,
    reply: Option<Receiver<Reply>>,
    question: String,
    draft: String,
    composing: bool,
    evidence: String,
    evidence_open: bool,
    error: Option<String>,
}
fn time(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|x| {
            x.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
fn interval(r: &Report) -> String {
    let start = time(r.start);
    let end = time(r.end);
    let short = match (start.split_once(' '), end.split_once(' ')) {
        (Some((a, _)), Some((b, t))) if a == b => t,
        _ => &end,
    };
    format!("{start}–{short}")
}
fn prose(out: &mut String, s: &str) {
    for line in s.lines().filter(|l| !l.trim().is_empty()) {
        let _ = writeln!(out, "│ {}", line.trim());
    }
}

impl Journal {
    pub(super) fn panel_thread(&self, session: &str) -> serde_json::Value {
        if session != self.session || self.thread.is_empty() {
            return serde_json::Value::Null;
        }
        serde_json::json!({"id":self.thread,"comments":self.comments,"busy":self.reply.is_some(),"error":self.error})
    }
    pub(super) fn report_model(&self) -> &str {
        match self.model.as_str() {
            "local" => "",
            "" => crate::config::config()
                .timeline
                .report_model
                .as_deref()
                .unwrap_or_default(),
            model => model,
        }
    }

    pub(super) fn thread_text(&self) -> String {
        let mode = if self.composing {
            "输入模式"
        } else {
            "浏览模式"
        };
        let mut out = format!("◆ {}\t{mode}\n", self.title);
        if !self.evidence.is_empty() {
            let _ = writeln!(
                out,
                "◉ {} 证据\tEnter",
                if self.evidence_open { "⌄" } else { "›" }
            );
            if self.evidence_open {
                prose(&mut out, &self.evidence);
            }
        }
        let _ = writeln!(out, "◆ 讨论  {}\t仅此节点", self.comments.len());
        for c in &self.comments {
            let speaker = if c.role == "user" {
                "◉ 你"
            } else {
                "◆ 助手"
            };
            let _ = writeln!(out, "{speaker}\t{}", c.at.map(time).unwrap_or_default());
            prose(&mut out, &c.text);
        }
        if self.reply.is_some() {
            out.push_str("◉ 你\n");
            prose(&mut out, &self.question);
            out.push_str("◉ 正在等待回复…\n");
        }
        if let Some(e) = &self.error {
            let _ = writeln!(out, "! {e}");
        }
        out.push_str("× 追问仅在此节点可见，引用后可继续编辑。\n");
        if self.composing {
            let _ = writeln!(out, "◉ {}▏", self.draft);
        } else {
            out.push_str("│ Tab 补充要求");
        }
        out
    }
    pub(super) fn cycle_inline(&mut self, b: &mut super::timeline_live::Browser) {
        self.filter = Some(match self.filter {
            Some(15) => 60,
            Some(60) => 240,
            _ => 15,
        });
        self.locate(b, false);
    }
    fn close_inline(&mut self) {
        self.reading = None;
        self.source_node = None;
        self.parents.clear();
        self.source = 0;
        self.raw = false;
        self.settings = false;
    }
    fn locate(&mut self, b: &mut super::timeline_live::Browser, explicit: bool) {
        let selected = b.selected();
        let reading = selected.is_some_and(|n| n.kind == "report");
        if reading {
            if let Some(r) = self
                .reports
                .iter()
                .find(|r| Some(&r.id) == selected.map(|n| &n.id))
            {
                if !self.anchor.is_some_and(|t| r.start <= t && t < r.end) {
                    self.anchor = Some(r.start + (r.end - r.start) / 2);
                }
            }
        } else if !explicit {
            self.anchor = None;
        }
        let open = explicit || (reading && b.open);
        let work = selected
            .filter(|_| !explicit && !reading && (b.cursor > 0 || b.open))
            .map(|n| n.id.clone());
        self.close_inline();
        b.resume_latest();
        self.sync_inline(b);
        let rows = self.rows();
        let target = self.position(&rows).map(|i| rows[i].id.clone());
        let id = work.or_else(|| target.filter(|_| explicit || reading));
        let pos = id
            .as_ref()
            .and_then(|id| b.nodes().position(|n| n.id == *id));
        if let (Some(id), Some(pos)) = (id, pos) {
            b.cursor = pos;
            if open {
                b.open = true;
                self.reading = Some(id);
            }
        }
    }
    pub(super) fn inline_target(&self, b: &super::timeline_live::Browser) -> Option<String> {
        let row = b.selected()?;
        if b.open && row.kind == "report" {
            if let Some(key) = &self.source_node {
                return (key.contains('@') && b.feed.source(key).is_some()).then(|| key.clone());
            }
            return self.reading.clone();
        }
        Some(row.id.clone())
    }
    pub(super) fn inline_quote(
        &self,
        b: &super::timeline_live::Browser,
    ) -> Option<crate::timeline_feed::Node> {
        let key = self.inline_target(b)?;
        let row = b.selected()?;
        if key == row.id {
            return Some(row.clone());
        }
        if let Some(report) = self.reports.iter().find(|r| r.id == key) {
            return Some(crate::timeline_feed::Node {
                id: key,
                title: headline(report),
                detail: report.text.clone(),
                ..Default::default()
            });
        }
        let mut n = b.feed.source(&key)?.clone();
        n.id = key;
        Some(n)
    }
    pub(super) fn render_live(&self, b: &super::timeline_live::Browser) -> String {
        let detail = (self.settings
            || (b.open
                && self.reading.is_some()
                && b.selected().is_some_and(|n| n.kind == "report")))
        .then(|| {
            if self.settings || self.source_node.is_some() || self.raw || !self.parents.is_empty() {
                return self.report_text(&b.feed);
            }
            let Some(r) = self
                .reports
                .iter()
                .find(|r| Some(&r.id) == self.reading.as_ref())
            else {
                return self.report_text(&b.feed);
            };
            let mut body = r.text.clone();
            let count = r.node_ids.len() + r.child_report_ids.len();
            let source = r
                .node_ids
                .get(self.source)
                .filter(|id| id.contains('@'))
                .and_then(|id| b.feed.source(id));
            let action = if let Some(n) = source {
                format!(
                    "S 来源  {}",
                    time(n.at)
                        .split_once(' ')
                        .map_or_else(String::new, |(_, t)| t.to_owned())
                )
            } else if count > 0 {
                "S 来源".into()
            } else {
                "收起".into()
            };
            let _ = write!(
                body,
                "\n↵ {action}{}\tQ 引用",
                if count > 1 { "  ←→" } else { "" }
            );
            body
        });
        b.render_inline(detail.as_deref())
    }

    fn sync_inline(&self, b: &mut super::timeline_live::Browser) {
        let period = self.filter.unwrap_or(15);
        let rows = self
            .reports
            .iter()
            .rev()
            .filter(|r| r.minutes == period)
            .map(|r| crate::timeline_feed::Node {
                id: r.id.clone(),
                at: r.end,
                kind: "report".into(),
                title: headline(r),
                metric: {
                    let range = interval(r);
                    if range.matches(' ').count() == 1 {
                        range.split_once(' ').unwrap().1.replace('–', " – ")
                    } else {
                        range
                    }
                },
                objective_id: b.feed.current.clone(),
                task_ids: if r.child_report_ids.is_empty() && !r.node_ids.is_empty() {
                    let mut common: Vec<_> = b
                        .feed
                        .objective()
                        .into_iter()
                        .flat_map(|o| &o.tasks)
                        .map(|t| t.id.clone())
                        .collect();
                    for key in &r.node_ids {
                        let Some(node) = b
                            .feed
                            .source(key)
                            .filter(|n| key.contains('@') && n.objective_id == b.feed.current)
                        else {
                            common.clear();
                            break;
                        };
                        common.retain(|id| node.task_ids.contains(id));
                        if common.is_empty() {
                            break;
                        }
                    }
                    common
                } else {
                    Vec::new()
                },
                detail: r.text.clone(),
                ..Default::default()
            })
            .collect();
        b.set_reports(rows, period, &self.reports);
    }
    fn rows(&self) -> Vec<&Report> {
        self.reports
            .iter()
            .rev()
            .filter(|r| self.filter.is_none_or(|m| r.minutes == m))
            .collect()
    }
    fn position(&self, rows: &[&Report]) -> Option<usize> {
        if let Some(t) = self.anchor {
            rows.iter().position(|r| r.start <= t && t < r.end)
        } else {
            (!rows.is_empty()).then_some(0)
        }
    }
    pub(super) fn report_text(&self, feed: &crate::timeline_feed::Feed) -> String {
        let mut out = String::new();
        if let Some(e) = &self.report_error {
            let _ = writeln!(out, "! {e}");
        }
        if self.settings {
            let model = self.report_model();
            let _ = writeln!(
                out,
                "◆ 自动报告 · 已开启\n│ 15 分钟 / 1 小时 / 4 小时\n│ 无新增进展时跳过\n│ 模型 · {}\n│ /timeline model 修改模型\n│ Esc 返回",
                if model.is_empty() {
                    "本地摘要"
                } else {
                    model
                }
            );
            return out;
        }
        if let Some(id) = &self.source_node {
            if id.contains('@')
                && let Some(n) = feed.source(id)
            {
                let _ = writeln!(out, "◆ {} · {}", time(n.at), n.title);
                prose(&mut out, &n.description());
            } else {
                out.push_str("! 来源不可用\n");
            }
            out.push_str("│ Esc 返回摘要");
            return out;
        }
        if let Some(id) = &self.reading {
            let Some(r) = self.reports.iter().find(|r| r.id == *id) else {
                return "! 该报告已移出历史记录 · Esc 返回".into();
            };
            if !self.parents.is_empty() {
                let _ = writeln!(out, "◆ 子摘要  {}", interval(r));
            }
            if self.raw || r.summary.groups().iter().all(|(_, items)| items.is_empty()) {
                prose(&mut out, &r.text);
            } else {
                for (label, items) in r.summary.groups() {
                    if !items.is_empty() {
                        let _ = writeln!(
                            out,
                            "◆ {}",
                            if label == "仍待确认" {
                                "覆盖范围 · 待核实"
                            } else {
                                label
                            }
                        );
                        for item in items {
                            prose(&mut out, item);
                        }
                    }
                }
            }
            if !r.node_ids.is_empty() || !r.child_report_ids.is_empty() {
                let count = r.node_ids.len() + r.child_report_ids.len();
                let _ = writeln!(out, "◆ 来源 {}/{} · ←→ 选择 S 打开", self.source + 1, count);
                if let Some(id) = r.node_ids.get(self.source) {
                    if id.contains('@')
                        && let Some(n) = feed.source(id)
                    {
                        let _ = writeln!(
                            out,
                            "◉ {} {}",
                            time(n.at),
                            if n.title.trim() == r.text.trim() {
                                "同上"
                            } else {
                                &n.title
                            }
                        );
                    } else {
                        out.push_str("│ 来源不可用\n");
                    }
                } else if let Some(id) = r.child_report_ids.get(self.source - r.node_ids.len()) {
                    if let Some(child) = self.reports.iter().find(|n| n.id == *id) {
                        let _ = writeln!(out, "◉ {} {}", time(child.start), headline(child));
                    } else {
                        out.push_str("│ 子报告已移出历史\n");
                    }
                }
            }
            let _ = writeln!(out, "× 模型  {}\t已保存", r.model);
            out.push_str("│ O 切换原文 · ↵ 收起 · Q 引用");
            return out;
        }
        out
    }
    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.tick {
            let result = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(_) => Some(Err("Report job stopped".into())),
            };
            if let Some(result) = result {
                self.tick = None;
                match result {
                    Ok((rows, due)) => {
                        self.due = due;
                        changed = self.report_error.take().is_some()
                            || rows.last().map(|r| &r.id) != self.reports.last().map(|r| &r.id);
                        self.reports = rows;
                    }
                    Err(e) => {
                        self.due = Some(chrono::Utc::now().timestamp() + 60);
                        self.report_error = Some(e);

                        changed = true;
                    }
                }
            }
        }
        if let Some(rx) = &self.reply {
            match rx.try_recv() {
                Ok((comments, error)) => {
                    self.reply = None;
                    self.comments = comments;
                    self.error = error;
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.reply = None;
                    self.error = Some("Reply job stopped".into());
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        changed
    }
}
impl App {
    pub(super) fn bind_journal(&mut self) -> bool {
        let Some(session) = self.active_client_session_id() else {
            self.timeline.browser = Default::default();
            self.journal = Default::default();
            return false;
        };
        if self.journal.session == session {
            return true;
        }
        let session = session.to_owned();
        self.timeline.browser = Default::default();
        self.journal = Journal {
            filter: Some(15),
            model: reports::load_model(&session).unwrap_or_default(),
            reports: reports::load(&session).unwrap_or_default(),
            due: reports::next_due(&session).unwrap_or_default(),
            session,
            ..Default::default()
        };
        self.journal.sync_inline(&mut self.timeline.browser);
        if self.timeline.view == TimelineView::Discussion {
            self.timeline.view = TimelineView::Live;
        }
        true
    }
    pub(super) fn poll_journal(&mut self) -> bool {
        if self.is_replay || !self.bind_journal() {
            return false;
        }
        let mut changed = self.journal.poll();
        if changed {
            self.journal.sync_inline(&mut self.timeline.browser);
        }
        if let Some(rx) = &self.journal.feed_read {
            match rx.try_recv() {
                Ok((feed, action)) => {
                    self.journal.feed_read = None;
                    if feed.revision != self.timeline.browser.feed.revision {
                        let browser = &mut self.timeline.browser;
                        browser.refresh(feed);
                        if !self.journal.reports.is_empty() {
                            self.journal.sync_inline(browser);
                        }
                        changed = true;
                    }
                    if let Some(a) = action
                        && a["session"].as_str() == Some(self.journal.session.as_str())
                        && let Some(key) = a["node"].as_str()
                        && let Some(mut n) = self.timeline.browser.feed.source(key).cloned()
                    {
                        n.id = key.to_owned();
                        let text = a["text"].as_str().unwrap_or_default();
                        match a["action"].as_str() {
                            Some("quote") => self.quote_node(&n, text),
                            Some("ask" | "open") => {
                                let text = if a["action"] == "open" { "" } else { text };
                                self.run_journal_command(
                                    &format!("discuss {} {}", n.id, text),
                                    false,
                                );
                            }
                            _ => {}
                        }
                        changed = true;
                    }
                }
                Err(TryRecvError::Disconnected) => self.journal.feed_read = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.journal.feed_read.is_none()
            && self
                .journal
                .feed_checked
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let session = self.journal.session.clone();
            let (tx, rx) = mpsc::channel();
            self.journal.feed_read = Some(rx);
            self.journal.feed_checked = Some(Instant::now());
            let enabled = self.herdr_panels.borrow().enabled();
            rt.spawn_blocking(move || {
                if let Ok(feed) = crate::timeline_feed::load(&session) {
                    let action = enabled.then(super::herdr_panels::take_action).flatten();
                    let _ = tx.send((feed, action));
                }
            });
        }
        let visible = self.client_focused
            && self.timeline_visible()
            && self.timeline.view == TimelineView::Live;
        changed |= self.timeline.browser.visibility(visible);
        if changed && self.todos_view_enabled {
            self.refresh_todos_view_now();
        }
        let active = self.is_processing() || changed;
        let idle = !active && !self.journal.was_active;
        if self.journal.tick.is_some()
            || (idle
                && self
                    .journal
                    .due
                    .is_none_or(|due| due > chrono::Utc::now().timestamp()))
        {
            return changed;
        }
        if active
            && self.journal.was_active
            && self
                .journal
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(15))
        {
            return changed;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return changed;
        };
        self.journal.was_active = active;
        self.journal.checked = Some(Instant::now());
        let session = self.journal.session.clone();
        let (tx, rx) = mpsc::channel();
        self.journal.tick = Some(rx);
        rt.spawn(async move {
            let result = reports::tick_feed(&session)
                .await
                .and_then(|rows| Ok((rows, reports::next_due(&session)?)))
                .map_err(|e| crate::message::redact_secrets(&e.to_string()));
            let _ = tx.send(result);
        });
        changed
    }
    pub(super) fn journal_command(&mut self, arg: &str) -> bool {
        self.run_journal_command(arg, true)
    }
    fn run_journal_command(&mut self, arg: &str, show: bool) -> bool {
        let (cmd, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let rest = rest.trim();
        if !matches!(cmd, "reports" | "model" | "discuss" | "reply") {
            return false;
        }
        if !self.bind_journal() && cmd != "reports" {
            self.set_status_notice("Timeline needs an active session");
            return true;
        }
        if cmd == "model" {
            if !rest.is_empty() {
                let value = if rest == "default" { "" } else { rest };
                if value.len() > 256
                    || value.contains(char::is_whitespace)
                    || value.contains(char::is_control)
                {
                    self.set_status_notice("Use /timeline model provider:model");
                    return true;
                }
                if let Err(e) = reports::save_model(&self.journal.session, value) {
                    self.set_status_notice(format!("Unable to save model · {e}"));
                    return true;
                }
                self.journal.model = value.to_owned();
            }
            let model = if matches!(self.journal.model.as_str(), "" | "local") {
                "current"
            } else {
                &self.journal.model
            };
            let reports = self.journal.report_model();
            let cfg = &crate::config::config().timeline;
            let effort = cfg
                .report_reasoning_effort
                .as_deref()
                .filter(|_| cfg.report_model.as_deref() == Some(reports))
                .unwrap_or_default();
            let reports = if reports.is_empty() { "local" } else { reports };
            self.set_status_notice(format!(
                "Reports · {reports} {effort} · Discussion · {model}"
            ));
            return true;
        }
        if cmd == "reports" {
            self.journal.filter = match rest {
                "" => self.journal.filter,
                "all" => self.journal.reports.last().map(|r| r.minutes).or(Some(15)),
                "15m" => Some(15),
                "1h" => Some(60),
                "4h" => Some(240),
                _ => {
                    self.set_status_notice("Use /timeline reports [15m|1h|4h|all]");
                    return true;
                }
            };
            self.timeline.view = TimelineView::Live;
            self.journal.locate(&mut self.timeline.browser, true);
            if self.journal.reading.is_none() {
                self.set_status_notice("当前范围没有可显示的摘要");
            }
        } else {
            if self.journal.reply.is_some() {
                self.set_status_notice("A Timeline answer is pending");
                return true;
            }
            let (node, question) = if cmd == "reply" {
                (self.journal.thread.as_str(), rest)
            } else {
                rest.split_once(' ').unwrap_or((rest, ""))
            };
            let state = self.current_todo_state();
            let task = node
                .strip_prefix('t')
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| state.0.get(i));
            let task = if cmd == "reply" {
                state.0.iter().find(|t| format!("task:{}", t.id) == node)
            } else {
                task.or_else(|| state.0.iter().find(|t| !node.is_empty() && t.id == node))
            };
            let (id, title, context) = if let Some(t) = task {
                (
                    format!("task:{}", t.id),
                    t.content.clone(),
                    format!(
                        "{} · {}\n{}\nBlocked by {}",
                        t.content,
                        t.status,
                        t.details.as_deref().unwrap_or_default(),
                        t.blocked_by.join(", ")
                    ),
                )
            } else if let Some(n) = self
                .timeline
                .browser
                .selected()
                .filter(|n| n.id == node && n.kind != "report")
                .or_else(|| self.timeline.browser.feed.source(node))
            {
                (
                    node.to_owned(),
                    n.title.clone(),
                    format!("{} · {}\n{}", n.title, n.status, n.description()),
                )
            } else if let Some(r) = self.journal.reports.iter().find(|r| r.id == node) {
                (r.id.clone(), r.id.clone(), r.text.clone())
            } else {
                self.set_status_notice("Use /timeline discuss t1 or a report ID");
                return true;
            };
            let session = self.journal.session.clone();
            let question = question.trim().to_owned();
            let comments = match discussion::load(&session, &id) {
                Ok(c) => c,
                Err(e) => {
                    self.set_status_notice(format!("Cannot load discussion · {e}"));
                    return true;
                }
            };
            if self.journal.thread != id {
                self.journal.draft.clear();
                self.journal.evidence_open = false;
            }
            self.journal.composing = false;
            self.journal.evidence = self
                .timeline
                .browser
                .selected()
                .filter(|n| n.id == id)
                .or_else(|| self.timeline.browser.feed.source(&id))
                .map(|n| format!("{} · {}\n{}", time(n.at), n.kind, n.description()))
                .unwrap_or_default();
            self.journal.thread = id.clone();
            self.journal.title = title;
            self.journal.comments = comments;
            self.journal.error = None;
            if !question.is_empty() {
                let Ok(rt) = tokio::runtime::Handle::try_current() else {
                    self.set_status_notice("Timeline model runtime unavailable");
                    return true;
                };
                let model = if matches!(self.journal.model.as_str(), "" | "local") {
                    if self.is_remote {
                        let Some(model) = self.effective_remote_provider_model() else {
                            self.set_status_notice("Waiting for the session model");
                            return true;
                        };
                        model
                    } else {
                        self.provider_model()
                    }
                } else {
                    self.journal.model.clone()
                };
                self.journal.question = question.clone();
                let (tx, rx) = mpsc::channel();
                self.journal.reply = Some(rx);
                rt.spawn(async move {
                    let result =
                        match discussion::ask(&session, &id, &context, &question, &model).await {
                            Ok(c) => (c, None),
                            Err(e) => (
                                discussion::load(&session, &id).unwrap_or_default(),
                                Some(e.to_string()),
                            ),
                        };
                    let _ = tx.send(result);
                });
            }
            if !show {
                return true;
            }
            self.timeline.view = TimelineView::Discussion;
        }
        self.set_todos_view_enabled(true, true);
        self.diff_pane_auto_scroll = true;
        self.diff_pane_scroll = usize::MAX;
        true
    }
}

fn headline(r: &Report) -> String {
    let mut sentences = r
        .text
        .trim()
        .split_inclusive(['。', '！', '？', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let first = sentences.next().unwrap_or("");
    let legacy = if first.starts_with("目标：") || first.starts_with("目标是") {
        sentences.next().unwrap_or(first)
    } else {
        first
    };
    let line = r
        .summary
        .progress
        .first()
        .map(String::as_str)
        .unwrap_or(legacy);
    let mut chars = line.chars();
    let mut result: String = chars.by_ref().take(32).collect();
    if chars.next().is_some() {
        if let Some((clause, _)) = result.rsplit_once(['，', '；'])
            && clause.chars().count() >= 12
        {
            result = clause.to_owned();
        }
        result.push('…');
    }
    result
}
impl App {
    pub(super) fn discussion_key(&mut self, key: crossterm::event::KeyCode, ctrl: bool) -> bool {
        use crossterm::event::KeyCode::*;
        let j = &mut self.journal;
        match key {
            Char('r') if ctrl => {
                let node = crate::timeline_feed::Node {
                    id: j.thread.clone(),
                    title: j.title.clone(),
                    ..Default::default()
                };
                let text = std::mem::take(&mut j.draft);
                j.composing = false;
                self.quote_node(&node, &text);
            }
            _ if ctrl => return false,
            Tab => j.composing = !j.composing,
            Esc if j.composing => j.composing = false,
            Enter if !j.composing => j.evidence_open = !j.evidence_open,
            Enter if j.reply.is_none() && !j.draft.trim().is_empty() => {
                let cmd = format!("reply {}", j.draft);
                self.journal_command(&cmd);
                if self.journal.reply.is_some() {
                    self.journal.draft.clear();
                }
            }
            Enter => return true,
            Backspace if j.composing => {
                j.draft.pop();
            }
            Char(ch) if j.composing => j.draft.push(ch),
            _ => return false,
        }
        self.refresh_todos_view_now();
        self.diff_pane_auto_scroll = self.journal.composing || self.journal.reply.is_some();
        self.diff_pane_scroll = 0;
        true
    }
    pub(super) fn report_key(&mut self, code: crossterm::event::KeyCode) -> bool {
        use crossterm::event::KeyCode::*;
        if self.timeline.view == TimelineView::Discussion && code == Esc && self.journal.composing {
            return self.discussion_key(code, false);
        }
        if self.timeline.view != TimelineView::Live {
            return false;
        }
        let b = &mut self.timeline.browser;
        let j = &mut self.journal;
        if !b.open || (!j.settings && !b.selected().is_some_and(|n| n.kind == "report")) {
            j.close_inline();
        }
        if b.quote.is_some() || b.source {
            return false;
        }
        if code == Char('s') && j.reading.is_some() && j.source_node.is_none() {
            return self.report_key(Tab);
        }
        if code == Char(',') && !j.settings && !b.focus_tasks && b.selected().is_some() {
            j.settings = !j.settings;
            b.open = true;
        } else if j.settings {
            if !matches!(code, Esc | Enter | Char('s')) {
                return false;
            }
            j.settings = false;
            b.open = j.reading.is_some();
        } else if code == Enter
            && !b.open
            && !b.focus_tasks
            && let Some(n) = b.selected().filter(|n| n.kind == "report")
        {
            j.reading = Some(n.id.clone());
            b.open = true;
        } else if j.source_node.is_some() {
            if code != Esc {
                return false;
            }
            j.source_node = None;
        } else if j.reading.is_some() {
            match code {
                Esc | Enter => {
                    j.raw = false;
                    if let Some((id, index)) = j.parents.pop() {
                        j.reading = Some(id);
                        j.source = index;
                    } else {
                        j.close_inline();
                        b.resume_if_latest();
                    }
                }
                Left | Right | Tab => {
                    let Some(r) = j.reports.iter().find(|r| Some(&r.id) == j.reading.as_ref())
                    else {
                        return false;
                    };
                    let count = r.node_ids.len() + r.child_report_ids.len();
                    if count == 0 {
                        return false;
                    }
                    if code == Left {
                        j.source = (j.source + count - 1) % count;
                    } else if code == Right {
                        j.source = (j.source + 1) % count;
                    } else if let Some(id) = r.node_ids.get(j.source) {
                        j.source_node = Some(id.clone());
                    } else if let Some(id) = r.child_report_ids.get(j.source - r.node_ids.len()) {
                        j.parents.push((r.id.clone(), j.source));
                        j.reading = Some(id.clone());
                        j.source = 0;
                        j.raw = false;
                    }
                }
                Char('o' | 'O') => j.raw = !j.raw,
                _ => return false,
            }
        } else {
            return false;
        }
        self.refresh_todos_view_now();
        self.diff_pane_auto_scroll = true;
        self.diff_pane_scroll = 0;
        true
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;
    #[test]
    fn report_preview_and_detail_keep_source_version() {
        use crate::timeline_feed::{Feed, Node};
        let old = Node {
            id: "work".into(),
            seq: 1,
            title: "历史版本".into(),
            ..Default::default()
        };
        let key = old.source_key();
        let feed = Feed {
            nodes: vec![Node {
                id: old.id.clone(),
                seq: 2,
                title: "最新版本".into(),
                history: vec![old],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut journal = Journal {reading:Some("r".into()),reports:vec![serde_json::from_value(serde_json::json!({"id":"r","start":0,"end":900,"minutes":15,"model":"","text":"摘要","nodeIds":[key]})).unwrap()],..Default::default()};
        for source in [None, Some(key)] {
            journal.source_node = source;
            let text = journal.report_text(&feed);
            assert!(text.contains("历史版本") && !text.contains("最新版本"));
        }
        journal.reports[0].node_ids = vec!["work".into()];
        for source in [None, Some("work".into())] {
            journal.source_node = source;
            let text = journal.report_text(&feed);
            assert!(text.contains("来源不可用") && !text.contains("最新版本"));
        }
    }
    #[test]
    fn timeline_report_anchor_survives_rollup_and_refresh() {
        let report = |minutes: u32, start: i64, text: &str| -> Report {
            serde_json::from_value(serde_json::json!({"id":format!("r{minutes}-{start}"),"minutes":minutes,"start":start,"end":start+60*i64::from(minutes),"text":text,"model":"local"})).unwrap()
        };
        assert_eq!(
            headline(&report(15, 0, "目标：构建。尚未部署。")),
            "尚未部署。"
        );
        let mut j = Journal {
            reports: vec![
                report(15, 0, "旧报告"),
                report(15, 900, "新报告。附录"),
                report(60, 0, "小时"),
            ],
            filter: Some(15),
            ..Default::default()
        };
        let mut b = super::super::timeline_live::Browser::default();
        b.feed.current = "g".into();
        b.feed.objectives.push(crate::timeline_feed::Objective {
            id: "g".into(),
            ..Default::default()
        });
        j.sync_inline(&mut b);
        let view = j.render_live(&b);
        assert!(view.find("新报告").unwrap() < view.find("旧报告").unwrap());
        assert!(!view.contains("附录"));
        j.anchor = Some(900);
        j.filter = Some(60);
        assert_eq!(j.position(&j.rows()), Some(0));
        j.filter = Some(15);
        j.reports.push(report(15, 1800, "新增"));
        assert_eq!(j.position(&j.rows()), Some(1));
        j.anchor = Some(2700);
        assert_eq!(j.position(&j.rows()), None);
        j.anchor = Some(900);
        j.locate(&mut b, true);
        assert_eq!(b.cursor, 1);
        assert!(j.render_live(&b).contains("附录"));
        j.cycle_inline(&mut b);
        assert_eq!(b.selected().unwrap().title, "小时");
        assert!(b.open);
    }
    #[test]
    fn timeline_inline_source_returns_to_report_and_quotes_pinned_version() {
        use crate::timeline_feed::{Node, Objective};
        use crossterm::event::KeyCode::*;
        let mut app = App::new_for_remote(None);
        app.timeline.view = TimelineView::Live;
        let b = &mut app.timeline.browser;
        b.feed.current = "g".into();
        b.feed.objectives.push(Objective {
            id: "g".into(),
            ..Default::default()
        });
        let old = Node {
            id: "n".into(),
            seq: 1,
            title: "旧结论".into(),
            ..Default::default()
        };
        b.feed.nodes.push(Node {
            id: "n".into(),
            seq: 2,
            at: 901,
            title: "新结论".into(),
            kind: "result".into(),
            history: vec![old],
            ..Default::default()
        });
        app.journal.reports.push(serde_json::from_value(serde_json::json!({"id":"r","minutes":15,"start":0,"end":900,"text":"阶段摘要","model":"local","nodeIds":["n@1"]})).unwrap());
        b.feed.objectives[0].tasks.push(crate::timeline_feed::Task {
            id: "t".into(),
            ..Default::default()
        });
        b.feed.nodes[0].history[0].objective_id = "g".into();
        b.feed.nodes[0].history[0].task_ids = vec!["t".into()];
        app.journal.sync_inline(b);
        b.task = Some("t".into());
        assert_eq!(b.nodes().next().unwrap().id, "r");
        app.journal.reports[0].node_ids.push("unavailable".into());
        app.journal.sync_inline(b);
        assert!(b.nodes().next().is_none());
        app.journal.reports[0].node_ids.pop();
        b.task = None;
        app.journal.sync_inline(b);
        b.cursor = 1;
        assert!(app.report_key(Enter));
        assert!(app.report_key(Tab));
        let b = &app.timeline.browser;
        let view = app.journal.render_live(b);
        assert!(
            view.contains("新结论") && view.contains("旧结论") && view.contains("Esc 返回摘要")
        );
        let quoted = app.journal.inline_quote(b).unwrap();
        assert_eq!(
            (quoted.id.as_str(), quoted.title.as_str()),
            ("n@1", "旧结论")
        );
        assert!(app.report_key(Esc));
        assert_eq!(
            app.journal.inline_target(&app.timeline.browser).as_deref(),
            Some("r")
        );
        assert!(app.timeline.browser.open);
        assert!(app.report_key(Enter));
        assert!(!app.timeline.browser.open);
        assert_eq!(app.timeline.browser.cursor, 1);
    }
    #[test]
    fn discussion_quote_appends_draft_without_sending() {
        use crossterm::event::KeyCode;
        let mut app = App::new_for_remote(None);
        app.input = "原草稿".into();
        app.timeline.view = TimelineView::Discussion;
        app.journal.thread = "n1".into();
        app.journal.title = "偏移".into();
        app.journal.evidence = "38 px".into();
        assert!(app.discussion_key(KeyCode::Enter, false));
        assert!(app.journal.thread_text().contains("38 px"));
        assert!(app.discussion_key(KeyCode::Tab, false));
        assert!(app.discussion_key(KeyCode::Char('测'), false));
        assert!(app.discussion_key(KeyCode::Char('r'), true));
        assert_eq!(app.input, "原草稿\n\n[引用 · n1 · 偏移]\n测");
        assert!(app.journal.reply.is_none());
    }
}
