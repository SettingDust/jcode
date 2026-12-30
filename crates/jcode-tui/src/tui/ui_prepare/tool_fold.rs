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

fn always_visible(name: &str) -> bool {
    let name = tools_ui::canonical_tool_name(name);
    crate::config::config()
        .display
        .always_visible_tools
        .iter()
        .any(|item| {
            let item = item.trim();
            item.eq_ignore_ascii_case(name)
                || (name == "apply_patch" && item.eq_ignore_ascii_case("apply patch"))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pin {
    None,
    Open,
    Native,
    Children,
}

fn is_spawn(tc: &crate::message::ToolCall) -> bool {
    tools_ui::canonical_tool_name(&tc.name) == "swarm" && tc.input["action"] == "spawn"
}

fn classify(msg: &DisplayMessage) -> (Pin, Option<(&str, Calls)>) {
    let Some(tc) = msg
        .tool_data
        .as_ref()
        .filter(|_| msg.effective_role() == "tool")
    else {
        return (Pin::None, None);
    };
    if matches!(tools_ui::canonical_tool_name(&tc.name), "schedule" | "todo") {
        return (Pin::Native, None);
    }
    let calls = nested_calls(msg, tc);
    let pin = if tools_ui::canonical_tool_name(&tc.name) == "batch" && calls.is_none() {
        Pin::Native
    } else if always_visible(&tc.name) {
        Pin::Open
    } else if let Some((_, calls)) = &calls
        && calls.names.iter().any(|name| always_visible(name))
    {
        if calls.total == 1 {
            Pin::Open
        } else {
            Pin::Children
        }
    } else {
        Pin::None
    };
    (pin, calls)
}

pub(super) fn candidate(msg: &DisplayMessage) -> bool {
    classify(msg).0 == Pin::None && eligible(msg)
}

fn eligible(msg: &DisplayMessage) -> bool {
    match msg.effective_role() {
        "assistant" => msg.content.trim().is_empty() || thought(msg),
        "user" | "jarvis_user" | "spacer" | "system" | "error" | "usage" | "meta" | "todos"
        | "swarm" | "background_task" => false,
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
    run_len_inner(messages, false)
}

fn run_len_inner(messages: &[DisplayMessage], first_checked: bool) -> usize {
    let mut n = 0;
    for msg in messages {
        if n > 0 && messages::is_kv_cache_footer(msg) && messages[n - 1].effective_role() == "tool"
        {
            n += 1;
            continue;
        }
        if !(first_checked && n == 0) && !candidate(msg) {
            break;
        }
        n += 1;
        if ends_run(msg) {
            break;
        }
    }
    n
}

// Appending or removing a tool can change which group is open, even across
// intervening replies, status messages and background notices.
pub(super) fn rewind(messages: &[DisplayMessage], at: usize, previous_len: usize) -> usize {
    let at = if at < previous_len || last_tool(&messages[at..]).is_some() {
        last_tool(&messages[..at]).unwrap_or(at)
    } else {
        at
    };
    run_start(messages, at)
}

fn run_start(messages: &[DisplayMessage], mut at: usize) -> usize {
    while at > 0
        && (candidate(&messages[at - 1]) || messages::is_kv_cache_footer(&messages[at - 1]))
        && !ends_run(&messages[at - 1])
    {
        at -= 1;
    }
    at
}

/// Resume following only when the row that paused scrolling is about to
/// disappear inside a completed activity group.
pub(crate) fn closes_paused_group(
    history: &[DisplayMessage],
    owner: usize,
    next: &DisplayMessage,
) -> bool {
    if next.effective_role() != "tool" {
        return false;
    }
    let Some(last) = last_tool(history) else {
        return false;
    };
    if !candidate(&history[last]) {
        return false;
    }
    let start = run_start(history, last);
    let run = &history[start..start + run_len(&history[start..])];
    start <= owner
        && owner < start + run.len()
        && !single_tool(run)
        && (start + run.len() < history.len()
            || run.last().is_some_and(ends_run)
            || !candidate(next))
}

fn single_tool(run: &[DisplayMessage]) -> bool {
    (run.len() == 1 || (run.len() == 2 && messages::is_kv_cache_footer(&run[1])))
        && run[0].effective_role() == "tool"
        && run[0].tool_data.is_some()
}

pub(crate) fn key(msg: &DisplayMessage, i: usize, group: bool) -> Option<(String, bool)> {
    // A pinned child breaks the surrounding run, not the parent's toggle.
    let pin = classify(msg).0;
    if !(pin == Pin::None && eligible(msg) || pin == Pin::Children && !group) {
        return None;
    }
    Some(fold_key(msg, i, group))
}

/// Reveal a tool result and its enclosing group without toggling either closed.
pub(crate) fn expand_for_jump(
    messages: &[DisplayMessage],
    index: usize,
    expanded: &mut std::collections::HashSet<(String, bool)>,
) -> bool {
    let Some(msg) = messages.get(index) else {
        return false;
    };
    if msg.effective_role() != "tool" || msg.tool_data.is_none() {
        return false;
    }
    let Some(result) = key(msg, index, false) else {
        return false;
    };
    let mut changed = expanded.insert(result);
    if candidate(msg) {
        let mut start = run_start(messages, index);
        // A footer following a pinned tool belongs to that tool, outside this run.
        if messages::is_kv_cache_footer(&messages[start]) && start < index {
            start += 1;
        }
        let count = run_len(&messages[start..]);
        if !single_tool(&messages[start..start + count]) {
            let active = active_group(start, count, last_tool(messages));
            let group = group_toggle(&messages[start], start, active);
            changed |= if active {
                expanded.remove(&group)
            } else {
                expanded.insert(group)
            };
        }
    }
    changed
}

#[cfg(test)]
mod jump_tests {
    use super::*;
    use std::collections::HashSet;

    fn tool() -> DisplayMessage {
        DisplayMessage::tool(
            "output".to_owned(),
            crate::message::ToolCall {
                id: "same".into(),
                name: "read".into(),
                input: serde_json::json!({"file_path": "test.rs"}),
                intent: None,
                thought_signature: None,
            },
        )
    }

    #[test]
    fn jump_opens_only_the_selected_occurrence_and_completed_group() {
        let messages = [tool(), tool(), DisplayMessage::system("break"), tool()];
        let mut open = HashSet::new();
        assert!(expand_for_jump(&messages, 1, &mut open));
        assert_eq!(
            open,
            HashSet::from([("0:same".into(), true), ("1:same".into(), false)])
        );
        assert!(!expand_for_jump(&messages, 1, &mut open));
    }

    #[test]
    fn jump_reopens_active_group_even_when_result_is_open() {
        let messages = [tool(), tool()];
        let result = fold_key(&messages[0], 0, false);
        let mut open = HashSet::from([result.clone(), group_toggle(&messages[0], 0, true)]);
        assert!(expand_for_jump(&messages, 0, &mut open));
        assert_eq!(open, HashSet::from([result]));
        assert!(!expand_for_jump(&messages, 0, &mut open));
    }

    #[test]
    fn jump_skips_invalid_targets_and_single_tool_group() {
        let messages = [
            tool(),
            DisplayMessage::system("KV cache miss: test"),
            DisplayMessage::system("break"),
            tool(),
        ];
        let mut open = HashSet::new();
        assert!(!expand_for_jump(&messages, usize::MAX, &mut open));
        assert!(!expand_for_jump(&messages, 2, &mut open));
        assert!(expand_for_jump(&messages, 0, &mut open));
        assert_eq!(open, HashSet::from([fold_key(&messages[0], 0, false)]));
    }
}

// Status rows and replies do not displace the most recent tool.
pub(crate) fn last_tool(messages: &[DisplayMessage]) -> Option<usize> {
    messages
        .iter()
        .rposition(|msg| msg.effective_role() == "tool")
}

pub(crate) fn active_group(start: usize, count: usize, last: Option<usize>) -> bool {
    last.is_some_and(|i| (start..start + count).contains(&i))
}

pub(crate) fn group_toggle(msg: &DisplayMessage, i: usize, active: bool) -> (String, bool) {
    let mut key = fold_key(msg, i, true);
    if active {
        key.0.insert_str(0, "active:");
    }
    key
}

fn fold_key(msg: &DisplayMessage, i: usize, group: bool) -> (String, bool) {
    // Tool IDs may be absent or reused across restored turns. Scope controls
    // to the displayed occurrence, including non-tool rows and live updates.
    let id = msg
        .tool_data
        .as_ref()
        .map(|tc| tc.id.as_str())
        .unwrap_or(msg.effective_role());
    (format!("{i}:{id}"), group)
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

fn header_width(width: u16, tc: &crate::message::ToolCall) -> u16 {
    if width >= 20
        && (tools_ui::is_edit_tool_name(&tc.name)
            || tools_ui::canonical_tool_name(&tc.name) == "batch")
    {
        width - 6
    } else {
        width
    }
}

fn tool_row(
    acc: &mut BodyAcc,
    width: u16,
    tc: &crate::message::ToolCall,
    prefix: String,
    failed: bool,
    usage: Line<'static>,
) {
    let dim = Style::default().fg(dim_color());
    let tone = if failed { Color::Red } else { accent_color() };
    let mut spans = vec![
        Span::styled(prefix, dim),
        Span::styled(
            format!(
                "{} {}",
                icon(tools_ui::canonical_tool_name(&tc.name)),
                tc.name.replace(char::is_control, " ")
            ),
            Style::default().fg(tone),
        ),
    ];
    if failed {
        spans.push(Span::styled(" ", Style::default().fg(tone)));
    }
    let intent = tc.intent.as_deref().unwrap_or("").trim();
    if !intent.is_empty() {
        spans.push(Span::raw(format!(
            "  {}",
            intent.replace(char::is_control, " ")
        )));
    }
    let budget = (width as usize).saturating_sub(spans.iter().map(Span::width).sum::<usize>() + 3);
    if budget > 3 {
        let summary = if is_spawn(tc) {
            "spawn".to_owned()
        } else {
            tools_ui::get_tool_summary_with_budget(tc, budget, Some(budget))
        };
        if !summary.trim().is_empty() && summary.trim() != intent {
            spans.push(Span::styled(
                format!("  {}", summary.trim().replace(char::is_control, " ")),
                dim,
            ));
        }
    }
    acc.push_auto(tools_ui::tool_header(
        &Line::from(spans),
        &usage,
        width.saturating_sub(1) as usize,
    ));
}

fn icon(name: &str) -> &'static str {
    match name {
        "edit" | "write" | "apply_patch" | "patch" => "",
        "batch" => "",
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
    #[serde(skip)]
    failed: bool,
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

fn nested_calls<'a>(
    msg: &'a DisplayMessage,
    tc: &crate::message::ToolCall,
) -> Option<(&'a str, Calls)> {
    match tools_ui::canonical_tool_name(&tc.name) {
        "codemode" => return codemode_calls(&msg.content),
        "batch" => {}
        _ => return None,
    }
    // Preserve incomplete receipts and outer diagnostics in the native renderer.
    let status = tools_ui::ToolStatus::new(Some(tc), &msg.content);
    let total = status.children.len();
    let counts = status.counts?;
    if total == 0
        || counts.unconfirmed > 0
        || counts.total() != total
        || status.failure.is_some()
        || counts.failed
            != status
                .children
                .iter()
                .filter(|c| c.failure.is_some())
                .count()
        || status.children.iter().any(|c| c.missing_status())
    {
        return None;
    }
    let mut calls = Calls {
        names: Vec::with_capacity(total),
        previews: Vec::with_capacity(total),
        activity: Vec::new(),
        total,
    };
    for child in status.children {
        let mut input = tools_ui::batch_subcall_params(child.input);
        if let Some(intent) = tools_ui::batch_subcall_intent(child.input, &input)
            && let Some(params) = input.as_object_mut()
        {
            params.insert("intent".into(), intent.into());
        }
        calls
            .names
            .push(tools_ui::canonical_tool_name(child.name).to_owned());
        calls.previews.push(Some(Preview {
            input,
            output: child.output?.to_owned(),
            truncated: false,
            failed: child.failure.is_some(),
        }));
    }
    Some((&msg.content, calls))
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
    if group {
        return None;
    }
    let (_, calls) = nested_calls(msg, tc)?;
    if always_visible(calls.names.get(child)?) {
        return None;
    }
    Some(child_key(index, &tc.id, child))
}

fn script_body(body: &str) -> &str {
    let body = body
        .trim()
        .strip_prefix("[codemode] ")
        .unwrap_or(body.trim());
    let body = match body.rsplit_once("\n\n[") {
        Some((text, footer))
            if footer.ends_with(']')
                && footer
                    .split_once(" tool call")
                    .is_some_and(|(n, _)| n.parse::<usize>().is_ok()) =>
        {
            text
        }
        _ => body,
    };
    if body == "result: undefined" {
        return "";
    }
    body.strip_prefix("result:\n").unwrap_or(body)
}

pub(super) fn render(
    ctx: &BodyRenderCtx<'_>,
    acc: &mut BodyAcc,
    i: usize,
    native: &mut Option<DisplayMessage>,
) -> bool {
    let Some(open) = ctx.app.and_then(|app| app.tool_folds()) else {
        return false;
    };
    let msg = &ctx.messages[i];
    if messages::is_kv_cache_footer(msg) && i > 0 {
        let prev = &ctx.messages[i - 1];
        if prev.effective_role() == "tool" && prev.tool_data.is_some() {
            if matches!(classify(prev).0, Pin::Open | Pin::Native)
                || (acc.tool_run.1 && open.contains(&fold_key(prev, i - 1, false)))
            {
                for mut line in
                    render_system_message(msg, ctx.width.saturating_sub(6), ctx.diff_mode)
                {
                    line.spans.insert(0, Span::raw("    "));
                    acc.push_auto(line);
                }
            }
            return true;
        }
    }
    let mut grouped = i < acc.tool_run.0;
    let (pin, calls) = classify(msg);
    let fixed = pin != Pin::None;
    if fixed {
        acc.tool_run = (i + 1, true);
        let tc = msg.tool_data.as_ref().unwrap();
        if pin == Pin::Native || ctx.anchored_images.by_tool.contains_key(&tc.id) {
            return false;
        }
    } else if !eligible(msg) {
        return false;
    } else if i >= acc.tool_run.0 {
        let count = run_len_inner(&ctx.messages[i..], true);
        if count == 0 {
            return false;
        }
        let run = &ctx.messages[i..i + count];
        let single = single_tool(run);
        grouped = !single;
        let last = *acc.last_tool.get_or_init(|| last_tool(ctx.messages));
        let active = active_group(i, count, last);
        let expanded = single || (active != open.contains(&group_toggle(msg, i, active)));
        acc.tool_run = (i + count, expanded);
        let arrow = if expanded {
            ui::GROUP_OPEN
        } else {
            ui::GROUP_CLOSED
        };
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
                if is_spawn(tc) {
                    tc.intent.clone().unwrap_or_else(|| "spawn".into())
                } else {
                    tools_ui::get_tool_activity_detail(tc)
                }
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
            acc.fold_rows.push((acc.lines.len(), true, None));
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
        trace.content = msg
            .content
            .lines()
            .filter(|l| msg.effective_role() != "assistant" || marked(l))
            .map(|line| {
                // reasoning_line_markup escapes Markdown before wrapping it.
                let marker = r"\*\*";
                let mut text = String::with_capacity(line.len());
                let mut rest = line;
                while let Some((before, tail)) = rest.split_once(marker) {
                    let Some((bold, after)) = tail.split_once(marker) else {
                        break;
                    };
                    text.push_str(before);
                    text.push_str(bold);
                    rest = after;
                }
                text.push_str(rest);
                text
            })
            .collect::<Vec<_>>()
            .join("\n");
        for mut line in render_reasoning_message(&trace, ctx.width.saturating_sub(4), ctx.diff_mode)
        {
            line.spans.insert(0, Span::raw("  "));
            acc.push_auto(line);
        }
        return true;
    }
    let Some(tc) = msg.tool_data.as_ref() else {
        return false;
    };
    let indent = if grouped && !fixed { "  " } else { "" };
    // Simple acknowledgements participate in the run without a detail toggle.
    let status = tools_ui::ToolStatus::new(Some(tc), &msg.content);
    let brief = tools_ui::canonical_tool_name(&tc.name) == "swarm"
        && matches!(
            tc.input["action"].as_str(),
            Some("message" | "stop" | "resume" | "retry")
        )
        && !status.failed()
        && msg.content.lines().nth(1).is_none();
    let keep_open = pin == Pin::Open || brief;
    let details = keep_open || open.contains(&fold_key(msg, i, false));
    let arrow = if keep_open {
        ""
    } else if details {
        FOLD_OPEN
    } else {
        FOLD_CLOSED
    };
    let parent = tools_ui::canonical_tool_name(&tc.name);
    let batch = parent == "batch";
    if batch && ctx.anchored_images.by_tool.contains_key(&tc.id) {
        return false;
    }
    if !keep_open {
        acc.fold_rows.push((acc.lines.len(), false, None));
    }
    let start = acc.lines.len();
    let single = calls.as_ref().is_some_and(|(_, calls)| calls.total == 1);
    if !single {
        tool_row(
            acc,
            if details && !batch {
                header_width(ctx.width, tc)
            } else {
                ctx.width
            },
            tc,
            if keep_open {
                indent.to_owned()
            } else {
                format!("{indent}{arrow} ")
            },
            status.failed(),
            messages::folded_usage(
                calls
                    .as_ref()
                    .map_or(msg.content.as_str(), |(body, _)| *body),
                msg.duration_secs,
            ),
        );
    }
    if brief {
        return true;
    }
    if details && is_spawn(tc) && !status.failed() {
        push_spawned_member(ctx, acc, msg, indent.len() + 4);
        let tasks = tc.input["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str());
        for text in tc.input["prompt"]
            .as_str()
            .into_iter()
            .chain(tasks)
            .chain([msg.content.as_str()])
        {
            for line in text.lines() {
                acc.push_auto(Line::from(format!(
                    "{indent}    │ {}",
                    line.replace(char::is_control, " ")
                )));
            }
        }
        return true;
    }
    if details || single || fixed {
        let content: &str = if let Some((body, mut calls)) = calls {
            if calls.previews.is_empty()
                && let Some(session) = ctx.app.and_then(|app| app.current_session_id())
                && let Some((_, data)) = msg.content.trim_end().rsplit_once("\n[codemode calls] ")
                && let Some(previews) = crate::tool::codemode_preview::load(&session, &tc.id, data)
                && let Ok(previews) = serde_json::from_value(previews)
            {
                calls.previews = previews;
            }
            for (child, name) in calls.names.iter().enumerate() {
                let pinned = always_visible(name);
                if !details && !single && !pinned {
                    continue;
                }
                if !single && !pinned {
                    acc.fold_rows.push((acc.lines.len(), false, Some(child)));
                }
                let expanded = if single {
                    details
                } else {
                    pinned || open.contains(&child_key(i, &tc.id, child))
                };
                let arrow = if single {
                    arrow
                } else if pinned {
                    ""
                } else if expanded {
                    FOLD_OPEN
                } else {
                    FOLD_CLOSED
                };
                let activity = calls.activity.get(child).and_then(Option::as_ref);
                let preview = calls.previews.get(child).and_then(Option::as_ref);
                let failed = activity.is_some_and(|(s, _)| s == "error")
                    || preview.is_some_and(|p| p.failed);
                let badge = match activity {
                    Some((s, _)) if s == "background" => " ◷",
                    _ if failed => " ",
                    _ => "",
                };
                let prefix = if single {
                    if keep_open {
                        format!("{parent} · ")
                    } else {
                        format!("{indent}{arrow} {parent} · ")
                    }
                } else if pinned {
                    "    ".into()
                } else {
                    format!("    {arrow} ")
                };
                let text = format!("{prefix}{} {name}{badge}", icon(name));
                let Some(preview) = preview else {
                    row(acc, ctx.width, text);
                    if expanded {
                        let detail = activity.map_or_else(
                            || "timing unavailable".into(),
                            |(s, ms)| format!("{s} · {ms} ms"),
                        );
                        row(
                            acc,
                            ctx.width,
                            format!("      │ {detail} · preview unavailable"),
                        );
                    }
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
                let width = ctx.width.saturating_sub(if single { 4 } else { 6 }).max(1);
                {
                    let background = if activity.is_some_and(|(s, _)| s == "background") {
                        "◷ "
                    } else {
                        ""
                    };
                    tool_row(
                        acc,
                        if single && expanded {
                            header_width(ctx.width, &sub)
                        } else {
                            ctx.width
                        },
                        &sub,
                        format!("{prefix}{background}"),
                        failed,
                        if expanded || single {
                            messages::folded_usage(
                                &preview.output,
                                if batch && single {
                                    msg.duration_secs
                                } else {
                                    activity.map(|(_, ms)| *ms as f32 / 1000.0)
                                },
                            )
                        } else {
                            Line::default()
                        },
                    );
                }
                if !expanded {
                    continue;
                }
                if preview.truncated {
                    row(acc, ctx.width, "      … output truncated".into());
                }
                if single
                    && (tools_ui::is_edit_tool_name(&sub.name)
                        || matches!(
                            tools_ui::canonical_tool_name(&sub.name),
                            "batch" | "swarm" | "schedule" | "todo"
                        )
                        || failed)
                {
                    let mut inner = DisplayMessage::tool(
                        if failed && !batch {
                            format!("Error: {}", preview.output)
                        } else {
                            preview.output.clone()
                        },
                        sub,
                    );
                    inner.duration_secs = activity.map(|(_, ms)| *ms as f32 / 1000.0);
                    *native = Some(inner);
                    return false;
                }
                if !tools_ui::is_edit_tool_name(&sub.name)
                    && !matches!(
                        tools_ui::canonical_tool_name(&sub.name),
                        "batch" | "swarm" | "schedule" | "todo"
                    )
                {
                    for line in preview.output.lines() {
                        acc.push_auto(Line::from(format!(
                            "{}│ {}",
                            if single { "    " } else { "      " },
                            line.replace(char::is_control, " ")
                        )));
                    }
                    continue;
                }
                let mut result = DisplayMessage::tool(String::new(), sub);
                result.duration_secs = calls
                    .activity
                    .get(child)
                    .and_then(Option::as_ref)
                    .map(|(_, ms)| *ms as f32 / 1000.0);
                result.content = if failed && !batch {
                    format!("Error: {}", preview.output)
                } else {
                    preview.output.clone()
                };
                let status = tools_ui::ToolStatus::new(result.tool_data.as_ref(), &result.content);
                let rendered = messages::render_tool_message_with_status(
                    &result,
                    width,
                    ctx.diff_mode,
                    &status,
                );
                let skip = usize::from(tools_ui::is_edit_tool_name(name));
                for mut line in rendered.into_iter().skip(skip) {
                    let indent = "      ";
                    line.spans.insert(0, Span::raw(indent));
                    acc.push_auto(line);
                }
            }
            if batch {
                if calls.previews.iter().flatten().any(|p| p.failed)
                    && let Some(target) = tool_message_copy_target(msg, acc.lines.len() - start)
                {
                    acc.copy_targets.push(offset_copy_target(target, start));
                }
                return true;
            }
            if !details {
                return true;
            }
            if calls.total > calls.names.len() {
                row(
                    acc,
                    ctx.width,
                    format!("    +{} more", calls.total - calls.names.len()),
                );
            }
            if tools_ui::ToolStatus::new(Some(tc), body).failed() {
                let mut result = msg.clone();
                result.content = body.to_owned();
                for line in messages::render_tool_message_with_status(
                    &result,
                    ctx.width,
                    ctx.diff_mode,
                    &tools_ui::ToolStatus::new(Some(tc), body),
                )
                .into_iter()
                .skip(1)
                {
                    acc.push_auto(line);
                }
                return true;
            }
            if single && calls.previews.first().is_some_and(Option::is_some) {
                return true;
            }
            script_body(body)
        } else {
            &msg.content
        };
        if tools_ui::is_edit_tool_name(&tc.name)
            || ctx.anchored_images.by_tool.contains_key(&tc.id)
            || matches!(
                tools_ui::canonical_tool_name(&tc.name),
                "batch" | "swarm" | "schedule"
            )
            || status.failed()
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
