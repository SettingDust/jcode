//! Fold only completed, routine results. Keep the underlying messages and their
//! boundaries intact for copying, history loading and incremental rendering.
use super::*;

fn eligible(ctx: &BodyRenderCtx<'_>, msg: &DisplayMessage) -> bool {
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

pub(super) fn render(ctx: &BodyRenderCtx<'_>, acc: &mut BodyAcc, i: usize) -> bool {
    let Some(open) = ctx.app.and_then(|app| app.tool_folds()) else {
        return false;
    };
    let msg = &ctx.messages[i];
    let Some(tc) = msg.tool_data.as_ref() else {
        return false;
    };
    if i >= acc.tool_run.0 {
        let count = ctx.messages[i..]
            .iter()
            .take_while(|m| eligible(ctx, m))
            .count();
        if count == 0 {
            return false;
        }
        let expanded = open.contains(&(tc.id.clone(), true));
        acc.tool_run = (i + count, expanded);
        let arrow = if expanded { "▾" } else { "▸" };
        let intent = tools_ui::get_tool_activity_detail(tc);
        let more = if count > 1 {
            format!(" +{}", count - 1)
        } else {
            String::new()
        };
        row(
            acc,
            ctx.width,
            format!("{arrow} {}{more}  {intent}", tc.name),
        );
    }
    if acc.tool_run.1 {
        let details = open.contains(&(tc.id.clone(), false));
        let arrow = if details { "▾" } else { "▸" };
        let summary = tools_ui::get_tool_summary_with_budget(
            tc,
            ctx.width as usize,
            Some(ctx.width as usize),
        );
        let intent = tc
            .intent
            .as_deref()
            .filter(|v| !v.is_empty() && *v != summary)
            .unwrap_or("");
        row(
            acc,
            ctx.width,
            format!("  {arrow} {}  {summary}  {intent}", tc.name),
        );
        if details {
            for line in msg.content.lines() {
                acc.push_auto(Line::from(format!(
                    "    │ {}",
                    line.replace(char::is_control, " ")
                )));
            }
        }
    }
    true
}
