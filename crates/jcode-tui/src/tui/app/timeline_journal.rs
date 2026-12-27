//! Per-client report scheduler and node conversation. Dropping the per-session
//! receiver on /clear also isolates replies that arrive after a session switch.
use super::{App, timeline_history};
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
    model: String,
    reports: Vec<Report>,
    filter: Option<u32>,
    tick: Option<Receiver<ReportResult>>,
    checked: Option<Instant>,
    was_active: bool,
    due: Option<i64>,
    last: Vec<String>,
    report_error: Option<String>,
    thread: String,
    title: String,
    comments: Vec<discussion::Comment>,
    reply: Option<Receiver<Reply>>,
    question: String,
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
fn prose(out: &mut String, s: &str) {
    for line in s.lines().filter(|l| !l.trim().is_empty()) {
        let _ = writeln!(out, "│ {}", line.trim());
    }
}
fn new_activity(last: &[String], next: &[String]) -> String {
    let overlap = (0..=last.len().min(next.len()))
        .rev()
        .find(|n| last[last.len() - n..] == next[..*n])
        .unwrap_or(0);
    next[overlap..].join("\n")
}
impl Journal {
    fn report_model(&self) -> &str {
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
    pub(super) fn filtered(&self) -> bool {
        self.filter.is_some()
    }
    pub(super) fn thread_text(&self) -> String {
        let mut out = format!("◆ {}\n", self.title);
        for c in &self.comments {
            out.push_str(if c.role == "user" {
                "◆ You\n"
            } else {
                "◆ Assistant\n"
            });
            prose(&mut out, &c.text);
        }
        if self.reply.is_some() {
            out.push_str("◆ You\n");
            prose(&mut out, &self.question);
            out.push_str("◉ Waiting for response…\n");
        }
        if let Some(e) = &self.error {
            let _ = writeln!(out, "! {e}");
        }
        out.push_str("│ /timeline reply <message>");
        out
    }
    pub(super) fn report_text(&self, expanded: bool) -> String {
        let mut out = String::new();
        if let Some(e) = &self.report_error {
            let _ = writeln!(out, "! {e}");
        }
        for r in self
            .reports
            .iter()
            .filter(|r| self.filter.is_none_or(|n| n == r.minutes))
        {
            let level = match r.minutes {
                15 => "15m",
                60 => "1h",
                _ => "4h",
            };
            let _ = writeln!(
                out,
                "◆ {level} · {} – {}",
                time(r.start),
                &time(r.end).get(6..).unwrap_or_default()
            );
            let _ = writeln!(out, "│ {} · {}", r.id, r.model);
            if expanded {
                prose(&mut out, &r.text);
            } else {
                let brief = r.text.split_whitespace().collect::<Vec<_>>().join(" ");
                let mut it = brief.chars();
                let mut text: String = it.by_ref().take(160).collect();
                if it.next().is_some() {
                    text.push('…');
                }
                prose(&mut out, &text);
            }
        }
        if out.is_empty() && self.filter.is_some() {
            out.push_str("◆ No reports for this interval yet");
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
                        self.last.clear();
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
            self.journal = Default::default();
            return false;
        };
        if self.journal.session == session {
            return true;
        }
        let session = session.to_owned();
        self.journal = Journal {
            model: reports::load_model(&session).unwrap_or_default(),
            reports: reports::load(&session).unwrap_or_default(),
            due: reports::next_due(&session).unwrap_or_default(),
            session,
            ..Default::default()
        };
        if self.timeline.view == TimelineView::Discussion {
            self.timeline.view = TimelineView::Live;
        }
        true
    }
    pub(super) fn poll_journal(&mut self) -> bool {
        if self.is_replay || !self.bind_journal() {
            return false;
        }
        let changed = self.journal.poll();
        if changed && self.todos_view_enabled {
            self.refresh_todos_view_now();
        }
        let active = self.is_processing();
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
        let first = active && !self.journal.was_active;
        self.journal.was_active = active;
        self.journal.checked = Some(Instant::now());
        let material = if idle {
            String::new()
        } else {
            let next = timeline_history::entries(self)
                .into_iter()
                .map(|(_, s)| s)
                .collect::<Vec<_>>();
            let mut material = if first {
                String::new()
            } else {
                new_activity(&self.journal.last, &next)
            };
            self.journal.last = next;
            let state = self.current_todo_state();
            if first || !material.is_empty() || !active {
                if let Some(title) = &state.1.title {
                    let _ = writeln!(material, "\n{title}");
                }
                for t in state
                    .0
                    .iter()
                    .filter(|t| t.status == "in_progress" || (!active && t.status == "completed"))
                    .take(24)
                {
                    let _ = writeln!(material, "\n{} · {}", t.status, t.content);
                }
            }
            if first && material.trim().is_empty() {
                material.push_str("Session active");
            }
            crate::message::redact_secrets(&material)
        };
        let session = self.journal.session.clone();
        let model = self.journal.report_model().to_owned();
        let (tx, rx) = mpsc::channel();
        self.journal.tick = Some(rx);
        rt.spawn(async move {
            let result = reports::tick(&session, chrono::Utc::now().timestamp(), &material, &model)
                .await
                .and_then(|rows| Ok((rows, reports::next_due(&session)?)))
                .map_err(|e| crate::message::redact_secrets(&e.to_string()));
            let _ = tx.send(result);
        });
        changed
    }
    pub(super) fn journal_command(&mut self, arg: &str) -> bool {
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
                "" | "all" => None,
                "15m" => Some(15),
                "1h" => Some(60),
                "4h" => Some(240),
                _ => {
                    self.set_status_notice("Use /timeline reports [15m|1h|4h|all]");
                    return true;
                }
            };
            self.timeline.view = TimelineView::Reports;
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
            self.timeline.view = TimelineView::Discussion;
        }
        self.set_todos_view_enabled(true, true);
        self.diff_pane_auto_scroll = true;
        self.diff_pane_scroll = usize::MAX;
        true
    }
}
