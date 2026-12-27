//! Cheap, session-scoped metadata for the terminal's native tabs.
//!
//! Diff counts are cumulative edit-output lines, matching the transcript's diff
//! badges, not a repository-wide `git diff` (other sessions may share the repo).
//! Time is the current/last observed working episode (including continuations),
//! never the age of an open tab or a fabricated lifetime total.
use super::{App, DisplayMessage, ProcessingStatus};
use crate::tui::herdr::{self, AgentState};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct TerminalTitleState {
    pub base: String,
    pub(super) herdr_todos: Option<HerdrTodos>,
    last_herdr: Option<(Instant, AgentState, String)>,
    pub(super) todo_title: Option<String>,
    pub session_id: String,
    pub last_sent: String,
    pub last_refresh: Option<Instant>,
    pub last_work: Option<Duration>,
}

pub(super) fn edit_line_counts(message: &DisplayMessage) -> (usize, usize) {
    let Some(tool) = message.tool_data.as_ref().filter(|tool| {
        message.role == "tool"
            && crate::tui::ui::tools_ui::is_edit_tool_name(&tool.name)
            && jcode_tui_tool_display::concise_tool_error_summary(&message.content).is_none()
    }) else {
        return (0, 0);
    };
    crate::tui::ui_diff::diff_change_counts_for_tool(tool, &message.content)
}

fn work_label(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, secs / 60 % 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn title_with_metrics(
    base: &str,
    counts: (usize, usize),
    work: Option<Duration>,
    active: bool,
) -> String {
    let mut title = base.to_owned();
    if counts != (0, 0) {
        title.push_str(&format!(" · +{} -{}", counts.0, counts.1));
    }
    if let Some(work) = work {
        title.push_str(&format!(
            " · {} ~{}",
            if active { "work" } else { "last" },
            work_label(work)
        ));
    } else if active {
        title.push_str(" · working");
    }
    title
}

pub(super) struct HerdrTodos {
    id: String,
    title: Option<String>,
    progress: String,
    blocked: bool,
}

impl HerdrTodos {
    pub(super) fn new(
        id: &str,
        todos: &[crate::todo::TodoItem],
        plan: &crate::todo::TodoPlan,
    ) -> Self {
        let done = todos
            .iter()
            .filter(|t| crate::todo::todo_status_is_completed(&t.status))
            .count();
        let blocked = done < todos.len()
            && todos.iter().all(|t| {
                crate::todo::todo_status_is_completed(&t.status)
                    || crate::todo::todo_requires_user_auth(t)
            });
        Self {
            id: id.into(),
            title: crate::todo::derive_session_title(todos, plan),
            blocked,
            progress: if todos.is_empty() {
                String::new()
            } else {
                format!("{done}/{}", todos.len())
            },
        }
    }
}

fn core_label(name: &str, task: Option<&str>) -> String {
    let label = crate::process_title::terminal_session_label(name, None);
    let task = task.unwrap_or_default().trim();
    let text = if task.is_empty() || task.eq_ignore_ascii_case(name) {
        label
    } else {
        format!("{label} · {task}")
    };
    crate::process_title::terminal_window_title(
        crate::id::session_icon(name),
        Some(&text),
        None,
        false,
    )
}

impl App {
    fn herdr_display_title<'a>(&'a self, title: &'a TerminalTitleState, id: &'a str) -> &'a str {
        let summary = title.herdr_todos.as_ref().filter(|t| t.id == id);
        self.session
            .custom_title
            .as_deref()
            .or_else(|| summary.and_then(|t| t.title.as_deref()))
            .or_else(|| {
                (summary.is_none() && title.session_id == id)
                    .then_some(title.todo_title.as_deref())
                    .flatten()
            })
            .or(self.session.title.as_deref())
            .or_else(|| crate::id::extract_session_name(id))
            .unwrap_or(id)
    }

    pub(super) fn sync_herdr_agent_state(&self) {
        if self.suppress_terminal_title_updates
            || !self.is_remote_client()
            || self.remote_startup_phase.is_some()
            || !herdr::active()
        {
            return;
        }
        let Some(id) = self.active_client_session_id() else {
            return;
        };
        let mut title = self.terminal_title.borrow_mut();
        // Todo snapshots are decoded when received. Never load local files on a UI tick.
        let summary = title.herdr_todos.as_ref().filter(|t| t.id == id);
        let display_title = self.herdr_display_title(&title, id);
        if herdr::core_terminal() {
            self.herdr_panels.borrow_mut().sync(self, id, display_title);
        }
        let state = if self.is_processing() {
            AgentState::Working
        } else if summary.is_some_and(|t| t.blocked) {
            AgentState::Blocked
        } else {
            AgentState::Idle
        };
        if title
            .last_herdr
            .as_ref()
            .is_some_and(|(at, last, session)| {
                *last == state
                    && session == id
                    && (herdr::core_terminal() || at.elapsed() < Duration::from_secs(1))
            })
        {
            return;
        }
        if herdr::core_terminal() {
            if herdr::report_core(state) {
                title.last_herdr = Some((Instant::now(), state, id.into()));
            }
            return;
        }
        let activity = match &self.status {
            ProcessingStatus::Idle => "Working",
            ProcessingStatus::Sending => "Requesting",
            ProcessingStatus::Connecting(_) => "Connecting",
            ProcessingStatus::Thinking(_) => "Thinking",
            ProcessingStatus::Streaming => "Responding",
            ProcessingStatus::WaitingForNetwork { .. } => "Reconnecting",
            ProcessingStatus::RunningTool(name) => match name.as_str() {
                "edit" | "apply_patch" | "write" => "Editing",
                "agentgrep" | "read" => "Searching",
                "bash" => "Running",
                "swarm" => "Coordinating",
                _ => "Using tools",
            },
        };
        let mut active = 0;
        let mut members = 0;
        for m in &self.remote_swarm_members {
            if m.session_id != id && m.role.as_deref() != Some("coordinator") {
                members += 1;
                active += usize::from(jcode_tui_render::swarm_gallery::is_active_status(&m.status));
            }
        }
        herdr::sync(
            state,
            id,
            herdr::Display {
                title: if herdr::show_title() {
                    display_title.into()
                } else {
                    String::new()
                },
                activity,
                progress: summary.map(|s| s.progress.clone()).unwrap_or_default(),
                swarm: if members > 0 {
                    format!("{active}/{members}")
                } else {
                    String::new()
                },
                background: self
                    .background_task_rows
                    .iter()
                    .filter(|r| r.status == crate::tui::BackgroundTaskRowStatus::Running)
                    .count(),
                compacting: self.remote_compacting,
                context: self
                    .current_stream_context_tokens()
                    .filter(|_| self.context_limit > 0)
                    .map(|n| (100.0 * n as f64 / self.context_limit as f64).round() as u32),
                diff: self.display_edit_line_counts,
                model: self.remote_provider_model.clone().unwrap_or_default(),
                provider: self.remote_provider_name.clone().unwrap_or_default(),
                effort: self.remote_reasoning_effort.clone().unwrap_or_default(),
            },
        );
        title.last_herdr = Some((Instant::now(), state, id.into()));
    }

    pub(super) fn set_terminal_title_base(&self, session_id: &str, base: String) {
        let mut state = self.terminal_title.borrow_mut();
        if state.session_id != session_id {
            let todos = state.herdr_todos.take().filter(|t| t.id == session_id);
            *state = TerminalTitleState::default();
            state.herdr_todos = todos;
            state.session_id = session_id.to_owned();
        }
        state.base = base;
        state.last_refresh = None;
        drop(state);
        self.refresh_terminal_title_metrics();
    }

    /// Tick-safe: no filesystem access, transcript scans, or subprocesses.
    /// At most one OSC title update per second, and only if the text changed.
    pub(super) fn refresh_terminal_title_metrics(&self) {
        if self.suppress_terminal_title_updates {
            return;
        }
        let mut state = self.terminal_title.borrow_mut();
        if state.base.is_empty()
            || state
                .last_refresh
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        state.last_refresh = Some(Instant::now());
        let active = self.is_processing();
        let work = if active {
            self.display_turn_duration_secs()
                .filter(|secs| secs.is_finite() && *secs >= 0.0)
                .map(Duration::from_secs_f32)
        } else {
            state.last_work
        };
        if active && work.is_some() {
            state.last_work = work;
        }
        let title = if herdr::core_terminal() {
            if !herdr::show_title() {
                return;
            }
            let id = state.session_id.as_str();
            let name = crate::id::extract_session_name(id).unwrap_or(id);
            core_label(name, Some(self.herdr_display_title(&state, id)))
        } else {
            title_with_metrics(&state.base, self.display_edit_line_counts, work, active)
        };
        if state.last_sent != title
            && crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle(&title)).is_ok()
        {
            state.last_sent = title;
        }
    }

    pub(super) fn remember_terminal_title_work(&self) {
        if let Some(secs) = self
            .display_turn_duration_secs()
            .filter(|secs| secs.is_finite() && *secs >= 0.0)
        {
            let mut state = self.terminal_title.borrow_mut();
            state.last_work = Some(Duration::from_secs_f32(secs));
            state.last_refresh = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::ToolCall;

    #[test]
    fn herdr_requires_all_remaining_tasks_to_need_authorization() {
        use crate::todo::{TodoItem, TodoPlan, TodoUserAuth};
        let mut todos = [
            TodoItem {
                status: "pending".into(),
                requires_user_auth: Some(TodoUserAuth {
                    reason: "Login".into(),
                }),
                ..Default::default()
            },
            TodoItem {
                status: "in_progress".into(),
                ..Default::default()
            },
        ];
        let plan = TodoPlan {
            title: Some("配置账号".into()),
            ..Default::default()
        };
        assert!(!HerdrTodos::new("one", &todos, &plan).blocked);
        todos[1].status = "completed".into();
        let summary = HerdrTodos::new("one", &todos, &plan);
        assert!(summary.blocked);
        assert_eq!(summary.progress, "1/2");
        assert_eq!(summary.title.as_deref(), Some("配置账号"));
        todos[0].status = "completed".into();
        assert!(!HerdrTodos::new("one", &todos, &plan).blocked);
    }

    #[test]
    fn terminal_title_counts_follow_append_remove_and_history_replace() {
        let mut app = super::super::tests::create_test_app();
        app.suppress_terminal_title_updates = true;
        let message = DisplayMessage::tool(
            "@@ -1 +1 @@\n-old\n+new\n+extra",
            ToolCall {
                id: "edit-1".into(),
                name: "edit".into(),
                input: serde_json::json!({"file_path": "example.rs"}),
                intent: None,
                thought_signature: None,
            },
        );
        app.push_display_message(message.clone());
        assert_eq!(app.display_edit_line_counts, (2, 1));
        app.push_display_message(DisplayMessage::user("continue"));
        assert_eq!(app.display_edit_line_counts, (2, 1));
        app.adjust_display_message_stats(&message, false);
        assert_eq!(app.display_edit_line_counts, (0, 0));
        app.replace_display_messages(vec![message.clone(), message]);
        assert_eq!(app.display_edit_line_counts, (4, 2));
        app.replace_display_messages(vec![]);
        assert_eq!(app.display_edit_line_counts, (0, 0));
    }

    #[test]
    fn terminal_title_work_freezes_and_resets_on_session_switch() {
        let mut app = super::super::tests::create_test_app();
        app.suppress_terminal_title_updates = true;
        app.set_terminal_title_base("first", "First task".into());
        app.visible_turn_started = Some(Instant::now() - Duration::from_secs(125));
        app.clear_visible_turn_started();
        let completed = app.terminal_title.borrow().last_work.unwrap();
        assert_eq!(completed.as_secs(), 125);
        app.remember_terminal_title_work();
        assert_eq!(app.terminal_title.borrow().last_work, Some(completed));
        app.set_terminal_title_base("first", "Renamed task".into());
        assert_eq!(app.terminal_title.borrow().last_work, Some(completed));
        app.set_terminal_title_base("second", "Second task".into());
        assert_eq!(app.terminal_title.borrow().last_work, None);
        assert!(app.terminal_title.borrow().last_sent.is_empty());
    }

    #[test]
    fn core_title_keeps_identity_when_the_task_changes() {
        assert_eq!(core_label("calf", Some("Calf")), "🐮 Calf");
        assert_eq!(
            core_label("calf", Some("右侧工作区")),
            "🐮 Calf · 右侧工作区"
        );
    }

    #[test]
    fn title_metrics_show_edits_and_current_or_last_turn() {
        let base = "🦊 Improve session tabs";
        assert_eq!(title_with_metrics(base, (0, 0), None, false), base);
        assert_eq!(
            title_with_metrics(base, (12, 3), Some(Duration::from_secs(125)), true),
            "🦊 Improve session tabs · +12 -3 · work ~2m05s"
        );
        assert_eq!(
            title_with_metrics(base, (0, 4), Some(Duration::from_secs(125)), false),
            "🦊 Improve session tabs · +0 -4 · last ~2m05s"
        );
        assert_eq!(
            title_with_metrics(base, (0, 0), None, true),
            "🦊 Improve session tabs · working"
        );
    }

    #[test]
    fn work_duration_boundaries_are_compact() {
        for (secs, expected) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m00s"),
            (3599, "59m59s"),
            (3600, "1h00m"),
            (90061, "25h01m"),
        ] {
            assert_eq!(work_label(Duration::from_secs(secs)), expected);
        }
    }

    #[test]
    fn edit_counts_ignore_failures_and_non_edit_output() {
        let mut message = DisplayMessage::tool(
            "@@ -1 +1 @@\n-old\n+new\n+extra",
            ToolCall {
                id: "edit-1".into(),
                name: "edit".into(),
                input: serde_json::json!({"file_path": "example.rs"}),
                intent: None,
                thought_signature: None,
            },
        );
        assert_eq!(edit_line_counts(&message), (2, 1));
        message.tool_data.as_mut().unwrap().name = "bash".into();
        assert_eq!(edit_line_counts(&message), (0, 0));
        message.tool_data.as_mut().unwrap().name = "edit".into();
        message.content = "Error: could not apply patch\n-old\n+new".into();
        assert_eq!(edit_line_counts(&message), (0, 0));
    }
}
