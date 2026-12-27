use super::{App, timeline_agents};
use crate::side_panel::{
    SidePanelPage, SidePanelPageFormat, SidePanelPageSource, SidePanelSnapshot,
};
use crate::todo::TodoItem;
use crate::tui::TimelineView;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

pub(super) const TODOS_VIEW_PAGE_ID: &str = "session_todos";
const TODOS_VIEW_TITLE: &str = "Timeline";

#[path = "todos_remote_cache.rs"]
pub(super) mod remote_cache;

pub(super) const WORKERS_ID: &str = "session_agents";
#[derive(Default)]
pub(super) struct Workers {
    pub page: Option<SidePanelPage>,
    previous: Option<String>,
    checked: Option<Instant>,
}

impl App {
    pub(super) fn workers_visible(&self) -> bool {
        self.side_panel.focused_page_id.as_deref() == Some(WORKERS_ID)
    }
    pub(super) fn decorate_workers(
        &self,
        mut snapshot: SidePanelSnapshot,
        focus: bool,
    ) -> SidePanelSnapshot {
        snapshot.pages.retain(|page| page.id != WORKERS_ID);
        if let Some(page) = &self.workers.page {
            snapshot.pages.push(page.clone());
            if focus {
                snapshot.focused_page_id = Some(WORKERS_ID.into());
            }
        }
        snapshot
    }
    pub(super) fn close_workers(&mut self) {
        if self.herdr_panels.get_mut().close() && self.workers.page.is_none() {
            return;
        }
        let previous = self.workers.previous.take();
        self.workers = Default::default();
        let mut snapshot = self.decorate_workers(self.side_panel.clone(), false);
        if self.workers_visible() {
            snapshot.focused_page_id = previous
                .filter(|id| snapshot.pages.iter().any(|p| p.id == *id))
                .or_else(|| snapshot.pages.first().map(|p| p.id.clone()));
        }
        self.apply_side_panel_snapshot(snapshot);
    }
    pub(super) fn poll_workers(&mut self) -> bool {
        if self.herdr_panels.get_mut().enabled() && self.workers.page.is_some() {
            let visible = self.workers_visible();
            self.close_workers();
            if visible {
                self.herdr_panels.get_mut().open();
            }
            return true;
        }
        if !self.workers_visible()
            || self
                .workers
                .checked
                .is_some_and(|at| at.elapsed().as_secs() < 1)
        {
            return false;
        }
        self.refresh_workers(false)
    }
    pub(super) fn worker_groups(&self) -> Vec<Vec<String>> {
        let mut groups = timeline_agents::groups(self);
        if self.remote_todos_payload.is_some() {
            let state = self.current_todo_state();
            let todos = &state.0;
            let mut agents = state.3.clone();
            crate::tui::ui::assign_gateway_icons(todos, &mut agents);
            for agent in &agents {
                let Some(icon) = agent.gateway_icon else {
                    continue;
                };
                let name = todos
                    .iter()
                    .find(|t| t.assigned_to.as_ref() == Some(&agent.session_id))
                    .and_then(|t| t.group.as_deref())
                    .unwrap_or("Worker");
                let label = format!(
                    "{icon} {}",
                    name.split_whitespace().collect::<Vec<_>>().join(" ")
                );

                if agent.status.is_empty() {
                    continue;
                }
                let activity = agent.activity.as_deref().unwrap_or(&agent.status);
                let mut lines = vec![format!("{label} · {activity}")];
                if let Some(live) = &agent.live_status {
                    let action = live.tool_name.as_deref().unwrap_or(&live.phase);
                    lines.push(format!("{action} · {}s", live.elapsed_ms / 1000));
                    {
                        let mut metrics = Vec::new();
                        if let Some(n) = live.input_tokens {
                            metrics.push(format!("↑{n}"));
                        }
                        if let Some(n) = live.output_tokens {
                            metrics.push(format!("↓{n}"));
                        }
                        if let Some(n) = live.output_tps_milli {
                            metrics.push(format!("{:.1} tps", n as f64 / 1000.));
                        }
                        if !metrics.is_empty() {
                            lines.push(metrics.join(" "));
                        }
                    }
                }
                groups.push(lines);
            }
        }
        groups
    }

    fn refresh_workers(&mut self, open: bool) -> bool {
        if open && self.herdr_panels.get_mut().open() {
            return true;
        }
        if !open && self.workers.page.is_none() {
            return false;
        }
        if open {
            if !self.workers_visible() {
                self.workers.previous = self.side_panel.focused_page_id.clone();
            }
            self.side_panel_user_hidden = false;
            self.side_panel_explicit_hidden = false;
        }
        self.workers.checked = Some(Instant::now());
        let worker_rows: Vec<_> = self.worker_groups().into_iter().flatten().collect();
        let content = if worker_rows.is_empty() {
            "◆ No subagents in this session".to_owned()
        } else {
            worker_rows
                .iter()
                .map(|row| format!("│ {row}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        if !open
            && self
                .workers
                .page
                .as_ref()
                .is_some_and(|p| p.content == content)
        {
            return false;
        }
        self.workers.page = Some(SidePanelPage {
            id: WORKERS_ID.into(),
            title: "Agents".into(),
            file_path: "agents://current-session".into(),
            format: SidePanelPageFormat::Markdown,
            source: SidePanelPageSource::Ephemeral,
            pdf_data: None,
            content,
            updated_at_ms: now_ms(),
        });
        let snapshot = self.decorate_workers(self.side_panel.clone(), open);
        self.apply_side_panel_snapshot(snapshot);
        true
    }
}

impl App {
    pub(super) fn current_todo_state(&self) -> std::sync::Arc<remote_cache::TodoState> {
        // A session-bound remote snapshot can arrive before History. SSH still
        // never reads local todo files, including for the requested resume id.
        let session_id = self
            .active_client_session_id()
            .or(self.resume_session_id.as_deref());
        if crate::tui::is_ssh_remote() || self.remote_todos_payload.is_some() {
            let payload = self
                .remote_todos_payload
                .as_ref()
                .filter(|(id, _)| Some(id.as_str()) == session_id)
                .map(|(_, payload)| payload.as_str());
            return remote_cache::load(&self.remote_todos_cache, payload);
        }
        std::sync::Arc::new((
            load_current_session_todos(session_id),
            load_current_session_plan(session_id),
            load_current_session_goals(session_id),
            Vec::new(),
        ))
    }

    pub(super) fn remote_todos_refresh_due(&mut self) -> bool {
        // Any client that renders from a server snapshot must keep polling it.
        // A local resume seeds `remote_todos_payload` before History, and from
        // then on `current_todo_state` ignores disk. Without polling, the card
        // froze at the resume snapshot while the stored plan kept advancing.
        if !(crate::tui::is_ssh_remote() || self.remote_todos_payload.is_some())
            || !(self.todos_view_enabled
                || self.workers.page.is_some()
                || (!self.timeline.disabled && !self.side_panel_explicit_hidden)
                || crate::tui::herdr::active())
            || self
                .remote_todos_requested_at
                .is_some_and(|at| at.elapsed() < self.remote_todos_poll_interval())
        {
            return false;
        }
        self.remote_todos_requested_at = Some(Instant::now());
        true
    }

    /// Todos only change while a turn runs (the todo tool) or through an
    /// explicit command, both of which clear `remote_todos_requested_at` for an
    /// immediate refresh. An idle session therefore needs only a slow safety
    /// poll: a 2s poll from every open window kept the shared server and each
    /// client waking for nothing.
    ///
    /// The fast poll during a turn exists to show changes made by something
    /// other than this session's own todo tool, such as a swarm worker. Nobody
    /// sees that in an unfocused window, and gaining focus refreshes at once,
    /// so a background turn polls slowly too.
    fn remote_todos_poll_interval(&self) -> std::time::Duration {
        // A server that pushes every change needs no poll at all. A request
        // is still sent when `remote_todos_requested_at` is cleared (focus,
        // the todo tool, attach), and this long interval only catches a push
        // that was somehow lost.
        if self.remote_todos_pushed {
            return std::time::Duration::from_secs(600);
        }
        if self.is_processing() && self.client_focused {
            std::time::Duration::from_secs(2)
        } else {
            std::time::Duration::from_secs(30)
        }
    }

    /// Ask for a fresh remote todo snapshot on the next tick.
    pub(super) fn request_remote_todos_refresh_soon(&mut self) {
        self.remote_todos_requested_at = None;
    }

    /// Store a server todo snapshot. Returns true when it differs from the one
    /// already held, which is the only case that needs a repaint.
    ///
    /// The safety poll answers with the same snapshot nearly every time.
    /// Treating each answer as a change cost a full frame per poll in every
    /// open window: measured 2.4 such frames a second across the clients of
    /// one machine, all repainting an unchanged todo list.
    pub(super) fn receive_remote_todos(&mut self, session_id: String, payload: String) -> bool {
        let expected = self
            .active_client_session_id()
            .or(self.resume_session_id.as_deref());
        if expected != Some(session_id.as_str()) {
            return false;
        }
        if self
            .remote_todos_payload
            .as_ref()
            .is_some_and(|(held_session, held)| *held_session == session_id && *held == payload)
        {
            return false;
        }
        self.remote_todos_payload = Some((session_id.clone(), payload));
        let state = self.current_todo_state();
        if crate::tui::herdr::active() {
            self.terminal_title.borrow_mut().herdr_todos = Some(
                super::terminal_title::HerdrTodos::new(&session_id, &state.0, &state.1),
            );
        }
        self.live_todo_worker_session = state
            .3
            .iter()
            .any(|worker| {
                worker.status == "running"
                    && state.0.iter().any(|todo| {
                        matches!(todo.status.as_str(), "in_progress" | "pending")
                            && todo.blocked_by.is_empty()
                            && !crate::todo::todo_requires_user_auth(todo)
                            && todo.assigned_to.as_deref() == Some(worker.session_id.as_str())
                    })
            })
            .then_some(session_id);
        self.refresh_workers(false);
        self.refresh_todos_view_now();
        true
    }

    /// Keep the last plan visible offline, but do not animate obsolete telemetry.
    pub(super) fn disconnect_todo_workers(&mut self) {
        self.remote_todos_pushed = false;
        self.request_remote_todos_refresh_soon();
        if let Some((id, raw)) = &self.remote_todos_payload
            && let Ok(serde_json::Value::Object(mut card)) = serde_json::from_str(raw)
            && card.remove("workers").is_some()
        {
            card.remove("worker_live");
            self.receive_remote_todos(id.clone(), serde_json::Value::Object(card).to_string());
        }
    }

    pub(super) fn todos_view_enabled(&self) -> bool {
        self.todos_view_enabled
    }

    pub(super) fn todo_card_background_tasks(
        &self,
        todos: &[TodoItem],
    ) -> Vec<crate::tui::ui::TodoCardBackgroundTask> {
        let mut tasks = Vec::new();
        for todo in todos {
            if !crate::todo::is_incomplete_todo(todo) {
                continue;
            }
            for id in &todo.waiting_on {
                if tasks
                    .iter()
                    .any(|task: &crate::tui::ui::TodoCardBackgroundTask| &task.task_id == id)
                {
                    continue;
                }
                if self.running_todo_await_dependency(id) {
                    tasks.push(crate::tui::ui::TodoCardBackgroundTask {
                        task_id: id.clone(),
                        label: "Swarm await".into(),
                        percent: None,
                    });
                    continue;
                }
                let Some(status) = self.running_todo_background_dependency(id) else {
                    continue;
                };
                let row = self
                    .background_task_rows_ref()
                    .iter()
                    .find(|row| &row.task_id == id);
                tasks.push(crate::tui::ui::TodoCardBackgroundTask {
                    task_id: id.clone(),
                    label: row
                        .map(|row| row.label.clone())
                        .or(status.display_name)
                        .unwrap_or(status.tool_name),
                    percent: row
                        .and_then(|row| row.percent)
                        .or_else(|| status.progress.and_then(|progress| progress.percent)),
                });
            }
        }
        tasks
    }

    /// Swarm workers referenced by `assigned_to` on any todo, snapshotted from
    /// the live member list the client already receives.
    fn todo_card_agents(&self, todos: &[TodoItem]) -> Vec<crate::tui::ui::TodoCardAgent> {
        if todos.iter().all(|todo| todo.assigned_to.is_none()) {
            return Vec::new();
        }
        self.remote_swarm_members
            .iter()
            .map(|member| {
                let mut agent = crate::tui::ui::TodoCardAgent::from_member(member);
                agent.shortcut = self.swarm_agent_shortcut_digit(&member.session_id);
                if jcode_tui_render::swarm_gallery::is_active_status(&member.status)
                    && let Some(received_at) = self.remote_swarm_members_received_at
                {
                    advance_todo_agent_elapsed(&mut agent, received_at.elapsed());
                }
                agent
            })
            .filter(|agent| {
                todos.iter().any(|todo| {
                    todo.assigned_to.as_deref().is_some_and(|assigned| {
                        assigned == agent.session_id || agent.name.as_deref() == Some(assigned)
                    })
                })
            })
            .collect()
    }

    pub(super) fn pinned_todos_payload_ref(&self) -> Option<&str> {
        if !self.is_replay || self.timeline_visible() {
            return None;
        }
        self.pinned_todos_payload.as_deref()
    }

    pub(super) fn set_todos_view_enabled(&mut self, enabled: bool, focus: bool) {
        if enabled && focus {
            self.side_panel_user_hidden = false;
            self.side_panel_explicit_hidden = false;
        }
        self.timeline.disabled = !enabled;
        self.todos_view_enabled = enabled;
        if enabled {
            self.refresh_todos_view_cache(true);
        } else {
            self.clear_todos_view_cache();
        }

        let mut snapshot = self.snapshot_without_todos_view();
        if enabled {
            snapshot = self.decorate_side_panel_with_todos_view(snapshot, focus);
        } else if snapshot.focused_page_id.is_none() {
            snapshot.focused_page_id = self
                .last_side_panel_focus_id
                .clone()
                .filter(|id| snapshot.pages.iter().any(|page| page.id == *id))
                .or_else(|| snapshot.pages.first().map(|page| page.id.clone()));
        }
        self.apply_side_panel_snapshot(snapshot);
    }

    pub(super) fn decorate_side_panel_with_todos_view(
        &self,
        mut snapshot: SidePanelSnapshot,
        focus_todos: bool,
    ) -> SidePanelSnapshot {
        if !self.todos_view_enabled {
            return snapshot;
        }

        snapshot.pages.retain(|page| page.id != TODOS_VIEW_PAGE_ID);
        snapshot.pages.push(self.todos_view_page());
        snapshot.pages.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        if focus_todos || snapshot.focused_page_id.is_none() {
            snapshot.focused_page_id = Some(TODOS_VIEW_PAGE_ID.to_string());
        }
        snapshot
    }

    pub(super) fn snapshot_without_todos_view(&self) -> SidePanelSnapshot {
        let mut snapshot = self.side_panel.clone();
        snapshot.pages.retain(|page| page.id != TODOS_VIEW_PAGE_ID);
        if snapshot.focused_page_id.as_deref() == Some(TODOS_VIEW_PAGE_ID) {
            snapshot.focused_page_id = None;
        }
        snapshot
    }

    pub(super) fn timeline_visible(&self) -> bool {
        self.side_panel.focused_page_id.as_deref() == Some(TODOS_VIEW_PAGE_ID)
    }
    pub(super) fn toggle_timeline(&mut self) {
        if !self.herdr_panels.get_mut().request("timeline") {
            self.set_todos_view_enabled(!self.timeline_visible(), true);
        }
    }
    pub(super) fn refresh_todos_view_if_needed(&mut self) -> bool {
        if self.is_replay
            || self.timeline.disabled
            || self
                .timeline
                .checked
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1))
        {
            return false;
        }
        self.timeline.checked = Some(Instant::now());
        if !self.todos_view_enabled {
            return self.auto_open_timeline();
        }
        if !self.refresh_todos_view_cache(false) {
            return false;
        }
        self.refresh_todos_view_page();
        true
    }
    fn auto_open_timeline(&mut self) -> bool {
        if self.is_replay
            || crate::tui::herdr::core_terminal()
            || self.timeline.disabled
            || self.side_panel_user_hidden
            || self.side_panel_explicit_hidden
            || self.side_panel.focused_page().is_some()
            || !crossterm::terminal::size().is_ok_and(|(w, _)| w >= 110)
        {
            return false;
        }
        if !self
            .current_todo_state()
            .0
            .iter()
            .any(crate::todo::is_incomplete_todo)
        {
            return false;
        }
        self.set_todos_view_enabled(true, false);
        true
    }
    pub(super) fn refresh_todos_view_now(&mut self) -> bool {
        if !self.todos_view_enabled {
            return self.auto_open_timeline();
        }
        let changed = self.refresh_todos_view_cache(true);
        self.refresh_todos_view_page();
        changed
    }

    fn clear_todos_view_cache(&mut self) {
        self.todos_view_markdown.clear();
        self.todos_view_markdown.shrink_to_fit();
        self.todos_view_updated_at_ms = now_ms();
        self.todos_view_rendered_hash = 0;
    }

    fn refresh_todos_view_page(&mut self) {
        if !self.todos_view_enabled {
            return;
        }

        let focus_todos = self.side_panel.focused_page_id.as_deref() == Some(TODOS_VIEW_PAGE_ID);
        let snapshot = self
            .decorate_side_panel_with_todos_view(self.snapshot_without_todos_view(), focus_todos);
        self.apply_side_panel_snapshot(snapshot);
    }

    fn refresh_todos_view_cache(&mut self, force: bool) -> bool {
        self.bind_journal();
        let session_id = self.active_client_session_id();
        let state = self.current_todo_state();
        let (todos, plan, goals, remote_agents) = &*state;
        let mut agents = self.todo_card_agents(todos);
        agents.extend_from_slice(remote_agents);
        let tasks = self.todo_card_background_tasks(todos);

        let label = timeline_agents::session_label(self);
        let mut owners: std::collections::HashMap<_, _> = todos
            .iter()
            .filter_map(|t| t.assigned_to.as_ref())
            .filter(|id| *id != "@self")
            .map(|id| (id.clone(), timeline_agents::identity(self, id)))
            .collect();
        crate::tui::ui::assign_gateway_icons(todos, &mut agents);
        for agent in &agents {
            let Some(icon) = agent.gateway_icon else {
                continue;
            };
            let name = todos
                .iter()
                .find(|t| t.assigned_to.as_ref() == Some(&agent.session_id))
                .and_then(|t| t.group.as_deref())
                .unwrap_or("Worker");
            let label = format!(
                "{icon} {}",
                name.split_whitespace().collect::<Vec<_>>().join(" ")
            );
            owners.insert(agent.session_id.clone(), label.clone());
        }
        let mut hash = DefaultHasher::new();
        label.hash(&mut hash);

        self.timeline.view.hash(&mut hash);
        let next_hash = hash.finish()
            ^ hash_todos_payload(session_id, todos, plan, goals)
            ^ super::timeline_history::fingerprint(self)
            ^ hash_background_tasks(&tasks)
            ^ hash_todo_card_agents(&agents);
        if !force && self.timeline.owners == owners && self.todos_view_rendered_hash == next_hash {
            return false;
        }

        let session_id = session_id.map(str::to_owned);
        let view = self.timeline.view;
        self.timeline.owners = owners;
        self.timeline.label = label;
        let mut body = self
            .timeline
            .project(session_id.as_deref(), todos, plan, &[], &tasks);
        match view {
            TimelineView::Live => {
                if todos.is_empty() {
                    let summaries = super::timeline_history::summaries(self);
                    body.insert_str(0, &summaries);
                }
                if self.timeline.expanded {
                    super::timeline::append_details(&mut body, goals, plan);
                }
            }
            TimelineView::Reports => {
                body = super::timeline_history::summaries(self);
                let history = super::timeline_history::entries(self);
                if !history.is_empty() {
                    body.push_str("◆ Recent activity\n");
                    for (time, event) in history {
                        body.push_str(&format!("│ {}\n", format!("{time} {event}").trim()));
                    }
                }
                super::timeline::append_details(&mut body, goals, plan);
                let reports = self.journal.report_text(self.timeline.expanded);
                if self.journal.filtered() {
                    body.clear();
                }
                if !reports.is_empty() {
                    body.push('\n');
                    body.push_str(&reports);
                }
                if body.is_empty() {
                    body.push_str("◆ No activity yet");
                }
            }
            TimelineView::Discussion => body = self.journal.thread_text(),
        }
        self.todos_view_markdown = body;
        self.todos_view_updated_at_ms = now_ms();
        self.todos_view_rendered_hash = next_hash;
        true
    }

    fn todos_view_page(&self) -> SidePanelPage {
        SidePanelPage {
            id: TODOS_VIEW_PAGE_ID.to_string(),
            title: TODOS_VIEW_TITLE.to_string(),
            file_path: "timeline://current-session".to_string(),
            format: SidePanelPageFormat::Markdown,
            pdf_data: None,
            source: SidePanelPageSource::Ephemeral,
            content: if self.todos_view_markdown.trim().is_empty() {
                todos_view_placeholder_markdown()
            } else {
                self.todos_view_markdown.clone()
            },
            updated_at_ms: self.todos_view_updated_at_ms.max(1),
        }
    }
}

pub(super) fn todos_view_status_message(app: &App) -> String {
    format!(
        "Timeline: {}. Toggle with {}. /timeline [on|off|expand|collapse|live|reports|model|discuss].",
        if app.todos_view_enabled() {
            "on"
        } else {
            "off"
        },
        crate::tui::keybind::todo_card_key_label()
    )
}

pub(super) fn handle_todos_view_command(app: &mut App, trimmed: &str) -> bool {
    let (command, arg) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
    if command == "/workers" || (command == "/timeline" && arg.trim() == "agents") {
        match arg.trim() {
            "off" => app.close_workers(),
            "" if app.workers_visible() || app.herdr_panels.borrow().visible() => app.close_workers(),
            "" | "on" | "agents" => {
                app.refresh_workers(true);
            }
            _ => app.set_status_notice("Usage /workers [on|off]"),
        }
        return true;
    }
    if !matches!(command, "/timeline" | "/todos" | "/todo") {
        return false;
    }
    let arg = arg.trim();
    let action = match arg {
        "on" | "panel on" | "card" | "pin" | "pin on" | "live" | "expand" => Some("show"),
        "off" | "panel off" | "pin off" | "collapse" => Some("hide"),
        _ => None,
    };
    if action.is_some_and(|a| app.herdr_panels.get_mut().request(a)) {
        return true;
    }
    if app.journal_command(arg) {
        return true;
    }
    match arg {
        "" | "panel" => app.toggle_timeline(),
        "card" | "pin" | "pin on" => app.set_todos_view_enabled(true, true),
        "pin off" => app.set_todos_view_enabled(false, false),
        "on" | "panel on" => app.set_todos_view_enabled(true, true),
        "off" | "panel off" => app.set_todos_view_enabled(false, false),
        "expand" | "collapse" | "live" => {
            match arg {
                "live" => app.timeline.view = TimelineView::Live,
                _ => app.timeline.expanded = arg == "expand",
            }
            app.set_todos_view_enabled(true, true);
            app.diff_pane_auto_scroll = true;
            app.diff_pane_scroll = usize::MAX;
        }
        "status" => {
            app.push_display_message(crate::tui::DisplayMessage::system(
                todos_view_status_message(app),
            ));
        }
        _ => {
            app.push_display_message(crate::tui::DisplayMessage::error(
                "Usage: /timeline [on|off|expand|collapse|live|reports|model|discuss|status]"
                    .to_string(),
            ));
        }
    }

    true
}

fn load_current_session_todos(session_id: Option<&str>) -> Vec<TodoItem> {
    let Some(session_id) = session_id else {
        return Vec::new();
    };
    visible_todos(crate::todo::load_todos(session_id).unwrap_or_else(|error| {
        crate::logging::debug(&format!("Could not load current todos: {error}"));
        Vec::new()
    }))
}

// Project live lists without rewriting old snapshots or replay events.
fn visible_todos(mut items: Vec<TodoItem>) -> Vec<TodoItem> {
    items.retain(|item| !crate::todo::todo_status_is_cancelled(&item.status));
    items
}

fn load_current_session_goals(session_id: Option<&str>) -> Vec<crate::todo::TodoGoal> {
    let Some(session_id) = session_id else {
        return Vec::new();
    };
    crate::todo::load_goals(session_id).unwrap_or_default()
}

fn load_current_session_plan(session_id: Option<&str>) -> crate::todo::TodoPlan {
    let Some(session_id) = session_id else {
        return crate::todo::TodoPlan::default();
    };
    crate::todo::load_plan(session_id).unwrap_or_default()
}

fn hash_background_tasks(tasks: &[crate::tui::ui::TodoCardBackgroundTask]) -> u64 {
    if tasks.is_empty() {
        return 0;
    }
    let mut hasher = DefaultHasher::new();
    match serde_json::to_string(tasks) {
        Ok(serialized) => serialized.hash(&mut hasher),
        Err(error) => {
            crate::logging::warn(&format!(
                "Cannot fingerprint todo background tasks: {error}"
            ));
            // Avoid mistaking a failed encoding for an empty task list.
            tasks.len().hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn advance_todo_agent_elapsed(
    agent: &mut crate::tui::ui::TodoCardAgent,
    elapsed: std::time::Duration,
) {
    if let Some(live) = &mut agent.live_status {
        live.elapsed_ms = live
            .elapsed_ms
            .saturating_add(elapsed.as_millis().min(u64::MAX as u128) as u64);
    }
    for age in [
        &mut agent.age_secs,
        &mut agent.activity_age_secs,
        &mut agent.wait_age_secs,
    ]
    .into_iter()
    .flatten()
    {
        *age = age.saturating_add(elapsed.as_secs());
    }
}

fn hash_todo_card_agents(agents: &[crate::tui::ui::TodoCardAgent]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for agent in agents {
        agent.session_id.hash(&mut hasher);
        agent.shortcut.hash(&mut hasher);
        agent.status.hash(&mut hasher);
        agent.activity.hash(&mut hasher);
        agent.todo_statuses.hash(&mut hasher);
        agent.wait_reason.hash(&mut hasher);
        // The wire snapshot is small and includes every visible status field.
        serde_json::to_string(&agent.live_status)
            .unwrap_or_default()
            .hash(&mut hasher);
        // Hash every displayed age, including quiet activity and scoped waits.
        for age in [agent.age_secs, agent.activity_age_secs, agent.wait_age_secs] {
            age.map(|age| if age < 60 { age } else { age / 60 * 60 })
                .hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn hash_todos_payload(
    session_id: Option<&str>,
    todos: &[TodoItem],
    plan: &crate::todo::TodoPlan,
    goals: &[crate::todo::TodoGoal],
) -> u64 {
    let mut hasher = DefaultHasher::new();
    session_id.hash(&mut hasher);
    for todo in todos {
        todo.id.hash(&mut hasher);
        todo.content.hash(&mut hasher);
        todo.status.hash(&mut hasher);
        todo.priority.hash(&mut hasher);
        todo.group.hash(&mut hasher);
        todo.lane_after.hash(&mut hasher);
        todo.confidence.hash(&mut hasher);
        todo.completion_confidence.hash(&mut hasher);
        todo.blocked_by.hash(&mut hasher);
        todo.requires_user_auth
            .as_ref()
            .map(|auth| &auth.reason)
            .hash(&mut hasher);
        todo.waiting_on.hash(&mut hasher);
        todo.waiting_reason.hash(&mut hasher);
        todo.assigned_to.hash(&mut hasher);
        todo.details.hash(&mut hasher);
        todo.stage.hash(&mut hasher);
    }
    plan.title.hash(&mut hasher);
    plan.user_intention.hash(&mut hasher);
    plan.understands_user_intent.hash(&mut hasher);
    plan.future_work.hash(&mut hasher);
    for goal in goals {
        goal.group.hash(&mut hasher);
        goal.closed_feedback_loop.hash(&mut hasher);
        goal.feedback_loop.hash(&mut hasher);
        goal.feedback_loop_relevance.hash(&mut hasher);
        goal.feedback_loop_coverage.hash(&mut hasher);
        goal.feedback_loop_traceability.hash(&mut hasher);
        goal.delivery_state.hash(&mut hasher);
        goal.verification_state.hash(&mut hasher);
        goal.difficulty.hash(&mut hasher);
        goal.autonomy.hash(&mut hasher);
        goal.stopping_evidence.hash(&mut hasher);
        goal.cannot_complete.hash(&mut hasher);
    }
    hasher.finish()
}

fn todos_view_placeholder_markdown() -> String {
    "◆ No active plan".to_string()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|dur| dur.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "todos_view_tests.rs"]
mod tests;
