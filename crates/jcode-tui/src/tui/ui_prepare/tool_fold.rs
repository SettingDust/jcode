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
        "user" | "jarvis_user" | "spacer" | "system" | "error" | "usage" | "meta" => false,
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
struct Preview {
    input: serde_json::Value,
    output: String,
    truncated: bool,
}

#[derive(serde::Deserialize)]
struct Calls {
    #[serde(default)]
    previews: Vec<Option<Preview>>,
    names: Vec<String>,
    #[serde(default)]
    activity: Vec<Option<(String, u64)>>,
    total: usize,
}

fn codemode_calls(content: &str) -> Option<(&str, Calls)> {
    let (body, data) = content.trim_end().rsplit_once("\n[codemode calls] ")?;
    if data.len() > 2 * 1024 * 1024 || data.contains('\n') {
        return None;
    }
    let calls: Calls = serde_json::from_str(data).ok()?;
    if calls.total == 0 || calls.names.len() != calls.total.min(32) {
        return None;
    }
    Some((body, calls))
}

pub(crate) fn child_header(text: &str) -> Option<usize> {
    let text = text.strip_prefix("    ")?;
    let text = text
        .strip_prefix(FOLD_OPEN)
        .or_else(|| text.strip_prefix(FOLD_CLOSED))?;
    let (_, number) = text.split_once("  #")?;

    let n = number.split_whitespace().next()?.parse::<usize>().ok()?;
    (1..=32).contains(&n).then(|| n - 1)
}

fn child_key(index: usize, id: &str, child: usize) -> (String, bool) {
    (format!("child:{index}:{child}:{id}"), false)
}

pub(crate) fn target_key(
    msg: &DisplayMessage,
    index: usize,
    group: bool,
    child: Option<usize>,
) -> Option<(String, bool)> {
    let Some(child) = child else {
        return key(msg, index, group);
    };
    let tc = msg.tool_data.as_ref()?;
    if group || tools_ui::canonical_tool_name(&tc.name) != "codemode" {
        return None;
    }
    let (_, calls) = codemode_calls(&msg.content)?;
    calls.names.get(child)?;
    Some(child_key(index, &tc.id, child))
}

impl Calls {
    fn rows(&self, expanded: impl Fn(usize) -> bool) -> Vec<String> {
        let mut rows = Vec::new();
        for (i, name) in self.names.iter().enumerate() {
            let open = expanded(i);
            let arrow = if open { FOLD_OPEN } else { FOLD_CLOSED };
            rows.push(format!("    {arrow} {} {name}  #{}", icon(name), i + 1));
            if open {
                let detail = match self.activity.get(i).and_then(Option::as_ref) {
                    Some((status, ms)) => format!("{status} · {ms} ms"),
                    None => "dispatched · timing unavailable".into(),
                };
                rows.push(format!("      │ {detail}"));
            }
        }
        let more = self.total - self.names.len();
        if more > 0 {
            rows.push(format!("    +{more} more"));
        }
        rows
    }
}

pub(super) fn render(ctx: &BodyRenderCtx<'_>, acc: &mut BodyAcc, i: usize) -> bool {
    let Some(open) = ctx.app.and_then(|app| app.tool_folds()) else {
        return false;
    };
    let msg = &ctx.messages[i];
    if messages::is_kv_cache_footer(msg) && i > 0 {
        let prev = &ctx.messages[i - 1];
        if prev.effective_role() == "tool" && prev.tool_data.is_some() && candidate(prev) {
            return !(acc.tool_run.1 && open.contains(&key(prev, i - 1, false).unwrap()));
        }
    }
    if !candidate(msg) {
        return false;
    }
    if i >= acc.tool_run.0 {
        let count = run_len(&ctx.messages[i..]);
        if count == 0 {
            return false;
        }
        let run = &ctx.messages[i..i + count];
        let single = count == 1 && msg.effective_role() == "tool" && msg.tool_data.is_some();
        let expanded = single || open.contains(&key(msg, i, true).unwrap());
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
        if !single {
            row(acc, ctx.width, format!("{arrow} {alert}{label}"));
        }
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
            "  {arrow} {}{} {}  {intent}  {summary}",
            if tools_ui::ToolStatus::new(Some(tc), &msg.content).failed() {
                " "
            } else {
                ""
            },
            icon(&tc.name),
            tc.name
        ),
    );
    if details {
        // Child folds share the parent message boundary.
        let calls = (tools_ui::canonical_tool_name(&tc.name) == "codemode")
            .then(|| codemode_calls(&msg.content))
            .flatten();
        let content: &str = if let Some((body, calls)) = calls {
            for text in calls.rows(|child| open.contains(&child_key(i, &tc.id, child))) {
                let Some(child) = child_header(&text) else {
                    row(acc, ctx.width, text);
                    continue;
                };
                let Some(Some(preview)) = calls.previews.get(child) else {
                    row(acc, ctx.width, text);
                    continue;
                };
                let mut sub = tc.clone();
                sub.name = calls.names[child].clone();
                sub.id = format!("{}:child:{child}", tc.id);
                sub.input = preview.input.clone();
                sub.intent = sub
                    .input
                    .get("intent")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let width = ctx.width.saturating_sub(6).max(1);
                let summary = tools_ui::get_tool_summary_with_budget(
                    &sub,
                    width as usize,
                    Some(width as usize),
                );
                let intent = sub
                    .intent
                    .as_deref()
                    .filter(|s| *s != summary)
                    .unwrap_or_default();
                let failed =
                    matches!(calls.activity.get(child), Some(Some((s, _))) if s == "error");
                let warning = if failed { " " } else { "" };
                row(
                    acc,
                    ctx.width,
                    format!("{text}  {warning}{intent}  {summary}"),
                );
                if !open.contains(&child_key(i, &tc.id, child)) {
                    continue;
                }
                if preview.truncated {
                    row(acc, ctx.width, "      … output truncated".into());
                }
                if !tools_ui::is_edit_tool_name(&sub.name)
                    && !matches!(
                        tools_ui::canonical_tool_name(&sub.name),
                        "swarm" | "schedule" | "todo"
                    )
                {
                    for line in preview.output.lines() {
                        acc.push_auto(Line::from(format!(
                            "      │ {}",
                            line.replace(char::is_control, " ")
                        )));
                    }
                    continue;
                }
                let mut result = msg.clone();
                result.duration_secs = calls
                    .activity
                    .get(child)
                    .and_then(Option::as_ref)
                    .map(|(_, ms)| *ms as f32 / 1000.0);
                result.content = if failed {
                    format!("Error: {}", preview.output)
                } else {
                    preview.output.clone()
                };
                result.tool_data = Some(sub);
                let status = tools_ui::ToolStatus::new(result.tool_data.as_ref(), &result.content);
                for mut line in messages::render_tool_message_with_status(
                    &result,
                    width,
                    ctx.diff_mode,
                    &status,
                ) {
                    line.spans.insert(0, Span::raw("      "));
                    acc.push_auto(line);
                }
            }
            if tools_ui::ToolStatus::new(Some(tc), body).failed() {
                let mut result = msg.clone();
                result.content = body.to_owned();
                for line in messages::render_tool_message_with_status(
                    &result,
                    ctx.width,
                    ctx.diff_mode,
                    &tools_ui::ToolStatus::new(Some(tc), body),
                ) {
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
