//! Fold activity between chat messages. Keep the underlying messages and their
//! boundaries intact for copying, history loading and incremental rendering.
use super::*;

// Only fold presentation markup already present in the transcript. Never
// request or persist any additional reasoning from the provider.
fn marked(line: &str) -> bool {
    let s = jcode_tui_markdown::REASONING_SENTINEL;
    line.trim()
        .strip_prefix('*')
        .and_then(|l| l.strip_suffix('*'))
        .is_some_and(|l| l.starts_with(s) && l.ends_with(s))
}

// A restored assistant record can carry tool names without any spoken text.
// Only a real reply ends the run. Its leading reasoning belongs to that run.
fn thought(msg: &DisplayMessage) -> bool {
    msg.effective_role() == "reasoning"
        || (msg.effective_role() == "assistant" && msg.content.lines().any(marked))
}

pub(super) fn candidate(msg: &DisplayMessage) -> bool {
    match msg.effective_role() {
        "assistant" => msg.content.trim().is_empty() || thought(msg),
        "user" | "jarvis_user" | "spacer" => false,
        // A login prompt needs its interactive link before the user can continue.
        _ => !messages::is_oauth_login_progress_card(msg),
    }
}

fn ends_run(msg: &DisplayMessage) -> bool {
    msg.effective_role() == "assistant"
        && msg
            .content
            .lines()
            .any(|l| !l.trim().is_empty() && !marked(l))
}

pub(crate) fn run_len(messages: &[DisplayMessage]) -> usize {
    let mut n = 0;
    for msg in messages.iter().take_while(|m| candidate(m)) {
        n += 1;
        if ends_run(msg) {
            break;
        }
    }
    n
}

pub(super) fn rewind(messages: &[DisplayMessage], mut at: usize) -> usize {
    while at > 0 && candidate(&messages[at - 1]) && !ends_run(&messages[at - 1]) {
        at -= 1;
    }
    at
}

pub(crate) fn key(msg: &DisplayMessage, i: usize, group: bool) -> Option<(String, bool)> {
    if !candidate(msg) {
        return None;
    }
    // Tool IDs may be absent or reused across restored turns. Scope controls
    // to the displayed occurrence, including non-tool rows and live updates.
    let id = msg
        .tool_data
        .as_ref()
        .map(|tc| tc.id.as_str())
        .unwrap_or(msg.effective_role());
    Some((format!("{i}:{id}"), group))
}

pub(super) fn answer(msg: &DisplayMessage) -> Option<DisplayMessage> {
    if msg.effective_role() != "assistant" || !candidate(msg) {
        return None;
    }
    let mut body = msg.clone();
    body.content = msg
        .content
        .lines()
        .filter(|line| !marked(line))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_string();
    (!body.content.trim().is_empty()).then_some(body)
}

fn row(acc: &mut BodyAcc, width: u16, text: String) {
    let line = Line::styled(
        text.replace(char::is_control, " "),
        Style::default().fg(dim_color()),
    );
    acc.push_auto(jcode_tui_render::truncate_line_with_ellipsis_to_width(
        &line,
        width.saturating_sub(1) as usize,
    ));
}

fn icon(name: &str) -> &'static str {
    match name {
        "edit" | "write" | "apply_patch" | "patch" => "",
        "read" => "",
        "agentgrep" | "session_search" | "conversation_search" => "",
        "bash" | "codemode" => "",
        "browser" | "websearch" | "webfetch" => "",
        "jcode_docs" | "skill_manage" => "",
        _ => "",
    }
}

#[cfg(test)]
#[path = "codemode_fold_tests.rs"]
mod codemode_fold_tests;

#[derive(serde::Deserialize)]
struct Calls {
    names: Vec<String>,
    total: usize,
}

fn codemode_calls(content: &str) -> Option<(&str, Calls)> {
    let (body, data) = content.trim_end().rsplit_once("\n[codemode calls] ")?;
    if data.len() > 32768 || data.contains('\n') {
        return None;
    }
    let calls: Calls = serde_json::from_str(data).ok()?;
    if calls.total == 0 || calls.names.len() != calls.total.min(32) {
        return None;
    }
    Some((body, calls))
}

impl Calls {
    fn rows(&self) -> impl Iterator<Item = String> + '_ {
        let more = self.total - self.names.len();
        self.names.iter().enumerate().map(|(i, name)| {
            let branch = if i + 1 == self.total { "└─" } else { "├─" };
            format!("    {branch} {} {name}", icon(name))
        }).chain((more > 0).then(|| format!("    └─ +{more} more")))
    }
}

pub(super) fn render(ctx: &BodyRenderCtx<'_>, acc: &mut BodyAcc, i: usize) -> bool {
    let Some(open) = ctx.app.and_then(|app| app.tool_folds()) else {
        return false;
    };
    let msg = &ctx.messages[i];
    if !candidate(msg) {
        return false;
    }
    if i >= acc.tool_run.0 {
        let count = run_len(&ctx.messages[i..]);
        if count == 0 {
            return false;
        }
        let run = &ctx.messages[i..i + count];
        let expanded = open.contains(&key(msg, i, true).unwrap());
        acc.tool_run = (i + count, expanded);
        let arrow = if expanded { FOLD_OPEN } else { FOLD_CLOSED };
        let first = run.iter().find_map(|m| m.tool_data.as_ref());
        let failed = run.iter().any(|m| {
            m.effective_role() == "error"
                || (m.effective_role() == "tool"
                    && tools_ui::ToolStatus::new(m.tool_data.as_ref(), &m.content).failed())
        });
        let thought = run.iter().any(thought);
        let label = if let Some(tc) = first {
            let n = run.iter().filter(|m| m.effective_role() == "tool").count();
            let more = if n > 1 {
                format!(" +{}", n - 1)
            } else {
                String::new()
            };
            let prefix = if thought { " Thinking · " } else { "" };
            format!(
                "{prefix}{} {}{more}  {}",
                icon(&tc.name),
                tc.name,
                tools_ui::get_tool_activity_detail(tc)
            )
        } else if thought {
            " Thinking".into()
        } else if msg.effective_role() == "swarm" {
            format!(" Activity · {}", msg.title.as_deref().unwrap_or("Swarm"))
        } else {
            let title = msg.title.as_deref().unwrap_or(msg.effective_role());
            format!(
                " Activity · {title}  {}",
                msg.content.lines().next().unwrap_or_default()
            )
        };
        let alert = if failed { "\u{f071} Error · " } else { "" };
        row(acc, ctx.width, format!("{arrow} {alert}{label}"));
    }
    if !acc.tool_run.1 {
        return true;
    }
    // Let the normal renderer supply system cards, background work and errors
    // inside an open group, retaining their rich content and copy controls.
    if !matches!(msg.effective_role(), "tool" | "assistant" | "reasoning") {
        return false;
    }
    if msg.effective_role() != "tool" {
        let mut trace = msg.clone();
        if msg.effective_role() == "assistant" {
            trace.content = msg
                .content
                .lines()
                .filter(|l| marked(l))
                .collect::<Vec<_>>()
                .join("\n");
        }
        for line in render_reasoning_message(&trace, ctx.width.saturating_sub(4), ctx.diff_mode) {
            acc.push_auto(line);
        }
        return true;
    }
    let Some(tc) = msg.tool_data.as_ref() else {
        return false;
    };
    let details = open.contains(&key(msg, i, false).unwrap());
    let arrow = if details { FOLD_OPEN } else { FOLD_CLOSED };
    let summary =
        tools_ui::get_tool_summary_with_budget(tc, ctx.width as usize, Some(ctx.width as usize));
    let intent = tc
        .intent
        .as_deref()
        .filter(|v| !v.is_empty() && *v != summary)
        .unwrap_or("");
    row(
        acc,
        ctx.width,
        format!(
            "  {arrow} {} {}  {summary}  {intent}",
            icon(&tc.name),
            tc.name
        ),
    );
    if details {
        // Keep children inside the parent message so its fold key and hit area
        // continue to cover the entire result, including nested calls.
        let calls = (tools_ui::canonical_tool_name(&tc.name) == "codemode")
            .then(|| codemode_calls(&msg.content))
            .flatten();
        let content: &str = if let Some((body, calls)) = calls {
            for text in calls.rows() {
                row(acc, ctx.width, text);
            }
            if tools_ui::ToolStatus::new(Some(tc), body).failed() {
                let mut result = msg.clone();
                result.content = body.to_owned();
                for line in messages::render_tool_message(&result, ctx.width, ctx.diff_mode) {
                    acc.push_auto(line);
                }
                return true;
            }
            body
        } else {
            &msg.content
        };
        if tools_ui::is_edit_tool_name(&tc.name)
            || ctx.anchored_images.by_tool.contains_key(&tc.id)
            || matches!(
                tools_ui::canonical_tool_name(&tc.name),
                "swarm" | "schedule"
            )
            || tools_ui::ToolStatus::new(Some(tc), &msg.content).failed()
        {
            return false;
        }
        for line in content.lines() {
            acc.push_auto(Line::from(format!(
                "    │ {}",
                line.replace(char::is_control, " ")
            )));
        }
    }
    true
}
