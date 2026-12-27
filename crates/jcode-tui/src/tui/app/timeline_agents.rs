use super::App;
use crate::protocol::SwarmMemberStatus;
use crate::tui::TuiState as _;

fn label(id: &str, friendly: Option<&str>) -> String {
    let friendly = friendly
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != id);
    let animal = crate::id::extract_session_name(id).filter(|s| !s.is_empty());
    let raw = friendly.or(animal).unwrap_or(id);
    let name = crate::id::extract_session_name(raw).unwrap_or(raw);
    let icon = crate::id::session_icon(name);
    let icon = if icon == "💫" {
        animal.map(crate::id::session_icon).unwrap_or(icon)
    } else {
        icon
    };
    let name = if name.is_empty() {
        "Session".to_owned()
    } else if friendly.is_none() && name.chars().count() > 16 {
        let prefix: String = name.chars().take(8).collect();
        let suffix: String = name.chars().skip(name.chars().count() - 6).collect();
        format!("{prefix}…{suffix}")
    } else {
        name.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    format!("{icon} {name}")
}

pub(super) fn identity(app: &App, id: &str) -> String {
    let friendly = app
        .remote_swarm_members
        .iter()
        .find(|m| m.session_id == id)
        .and_then(|m| m.friendly_name.as_deref());
    if friendly.is_none() && app.active_client_session_id() == Some(id) {
        return label(id, app.session_display_name().as_deref());
    }
    label(id, friendly)
}

pub(super) fn session_label(app: &App) -> String {
    let id = app
        .active_client_session_id()
        .or(app.resume_session_id.as_deref())
        .unwrap_or_default();
    identity(app, id)
}

fn describe(member: &SwarmMemberStatus) -> (&str, Option<&str>) {
    let runtime = &member.runtime;
    let live = runtime.live_status.as_ref();
    let detail = member.detail.as_deref();
    let wait = [
        runtime.wait_reason.as_deref(),
        runtime.todo_blocked_reason.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.trim().is_empty());
    let status = match member.status.as_str() {
        "completed" | "done" => return ("Completed", None),
        "failed" | "crashed" => return ("Failed", detail),
        "stopped" => return ("Stopped", None),
        "blocked" | "waiting_network" => "Blocked",
        "waiting" => "Waiting",
        _ if wait.is_some() => "Waiting",
        "running" | "streaming" | "thinking" | "working" => "Working",
        "ready" | "spawned" => "Ready",
        "idle" => "Idle",
        "" => "Unknown",
        other => other,
    };
    let todo = member.todo_items.iter().find(|t| t.status == "in_progress");
    let activity = [
        wait,
        live.and_then(|s| s.tool_intent.as_deref()),
        live.and_then(|s| s.status_detail.as_deref()),
        todo.map(|t| t.content.as_str()),
        detail,
        live.and_then(|s| s.tool_name.as_deref()),
        member.task_label.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.trim().is_empty());
    (status, activity)
}

pub(super) fn groups(app: &App) -> Vec<Vec<String>> {
    let Some(current) = app.active_client_session_id() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    // Transcript membership includes exact spawn results even without a todo assignment.
    for member in app.swarm_members_for_transcript() {
        if member.session_id == current {
            continue;
        }
        let name = label(&member.session_id, member.friendly_name.as_deref());
        let (status, activity) = describe(&member);
        let mut lines = vec![format!("{name} · {status}")];
        if let Some(text) = activity {
            lines.push(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        result.push(lines);
    }
    result
}

#[cfg(test)]
fn rows(app: &App) -> Vec<String> {
    groups(app).into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARK: &str = "session_shark_1712345678901_abcd";

    fn worker(id: &str, parent: &str) -> SwarmMemberStatus {
        serde_json::from_value(serde_json::json!({
            "session_id": id, "status": "running", "report_back_to_session_id": parent
        }))
        .unwrap()
    }

    #[test]
    fn identity_prefers_friendly_name_and_shortens_unknown_ids() {
        let mut app = App::new_for_remote(None);
        app.remote_session_id = Some(SHARK.into());
        assert_eq!(session_label(&app), "🦈 shark");
        let mut member = worker(SHARK, "root");
        member.friendly_name = Some("Builder".into());
        app.remote_swarm_members.push(member);
        assert_eq!(identity(&app, SHARK), "🦈 Builder");
        assert_eq!(identity(&app, "abcdefgh123456789xyz"), "💫 abcdefgh…789xyz");
    }

    #[test]
    fn unassigned_worker_tracks_activity_and_wait_until_completion() {
        let mut app = App::new_for_remote(None);
        app.swarm_enabled = true;
        app.remote_session_id = Some("root".into());
        assert!(rows(&app).is_empty());
        app.remote_swarm_members = vec![worker(SHARK, "root"), worker("foreign", "other")];
        assert_eq!(rows(&app), ["🦈 shark · Working"]);
        app.remote_swarm_members[0].detail = Some("Inspect\nfiles".into());
        assert_eq!(rows(&app), ["🦈 shark · Working", "Inspect files"]);
        app.remote_swarm_members[0].runtime.wait_reason = Some("Approval".into());
        assert_eq!(rows(&app), ["🦈 shark · Waiting", "Approval"]);
        app.remote_swarm_members[0].status = "completed".into();
        assert_eq!(rows(&app), ["🦈 shark · Completed"]);
        app.remote_session_id = None;
        assert!(rows(&app).is_empty());
    }
}
