//! Fold only completed, routine results. Keep the underlying messages and their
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

pub(super) fn candidate(msg: &DisplayMessage) -> bool {
    match msg.effective_role() {
        "tool" | "reasoning" => true,
        "assistant" => {
            msg.content.contains(jcode_tui_markdown::REASONING_SENTINEL)
                && msg.content.lines().any(marked)
        }
        _ => false,
    }
}

pub(crate) fn key(msg: &DisplayMessage, i: usize, group: bool) -> Option<(String, bool)> {
    if !candidate(msg) {
        return None;
    }
    let id = match &msg.tool_data {
        Some(tc) => tc.id.clone(),
        None => format!("thought:{i}:{}", msg.stable_cache_hash()),
    };
    Some((id, group))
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
    (!body.content.is_empty() || !body.tool_calls.is_empty()).then_some(body)
}

fn eligible(ctx: &BodyRenderCtx<'_>, msg: &DisplayMessage) -> bool {
    if msg.effective_role() != "tool" {
        return candidate(msg) && answer(msg).is_none();
    }
    let Some(tc) = msg.tool_data.as_ref() else {
        return false;
    };
    msg.effective_role() == "tool"
        && !tc.id.is_empty()
        && matches!(
            tools_ui::canonical_tool_name(&tc.name),
            "agentgrep"
                | "read"
                | "bash"
                | "webfetch"
                | "websearch"
                | "codemode"
                | "jcode_docs"
                | "batch"
                | "browser"
                | "skill_manage"
                | "session_search"
                | "conversation_search"
        )
        && tc.input.get("run_in_background").and_then(|v| v.as_bool()) != Some(true)
        && !ctx.anchored_images.by_tool.contains_key(&tc.id)
        && !tools_ui::ToolStatus::new(Some(tc), &msg.content).failed()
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
        "read" => "",
        "agentgrep" | "session_search" | "conversation_search" => "",
        "bash" | "codemode" => "",
        "browser" | "websearch" | "webfetch" => "",
        "jcode_docs" | "skill_manage" => "",
        _ => "",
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
        let count = if msg.effective_role() == "assistant" && answer(msg).is_some() {
            1
        } else {
            ctx.messages[i..]
                .iter()
                .take_while(|m| eligible(ctx, m))
                .count()
        };
        if count == 0 {
            return false;
        }
        let run = &ctx.messages[i..i + count];
        let expanded = open.contains(&key(msg, i, true).unwrap());
        acc.tool_run = (i + count, expanded);
        let arrow = if expanded { FOLD_OPEN } else { FOLD_CLOSED };
        let first = run.iter().find_map(|m| m.tool_data.as_ref());
        let thought = run.iter().any(|m| m.effective_role() != "tool");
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
        } else {
            " Thinking".into()
        };
        row(acc, ctx.width, format!("{arrow} {label}"));
    }
    if !acc.tool_run.1 {
        return true;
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
        for line in msg.content.lines() {
            acc.push_auto(Line::from(format!(
                "    │ {}",
                line.replace(char::is_control, " ")
            )));
        }
    }
    true
}
