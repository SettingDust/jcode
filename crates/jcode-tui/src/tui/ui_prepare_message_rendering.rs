//! Prepared message rendering.

use super::*;
use jcode_core::provider_block::ProviderBlock;

fn provider_block(msg: &DisplayMessage) -> Option<ProviderBlock> {
    if let Some(title) = msg.title.as_deref() {
        return ProviderBlock::from_detail(title);
    }
    // History can predate the display summary. Only inspect error rows and
    // the daemon's explicit guardrail notice, never user, model or tool text.
    match msg.role.as_str() {
        "error" => ProviderBlock::from_error(&msg.content),
        "system" => ProviderBlock::from_error(msg.content.strip_prefix("[guardrail] ")?),
        _ => None,
    }
}

fn push_provider_block(
    acc: &mut BodyAcc,
    msg: &DisplayMessage,
    block: ProviderBlock,
    width: u16,
    centered: bool,
) {
    let align = default_message_alignment("error", centered);
    let pad = if centered { "" } else { "  " };
    let heading = Line::from(Span::styled(
        format!("{pad}{} {}", ProviderBlock::SYMBOL, ProviderBlock::TITLE),
        Style::default()
            .fg(jcode_tui_style::theme::warning_color())
            .bold(),
    ));
    // Match wrap_lines_with_map's reserved last cell. Keep the heading on
    // one row while the explanation wraps just like ordinary chat prose.
    let heading = truncate_line_with_ellipsis_to_width(&heading, width.saturating_sub(1).into());
    let start = acc.lines.len();
    acc.push_auto(heading.alignment(align));
    acc.push_auto(Line::from(vec![Span::raw(pad), Span::raw(block.detail())]).alignment(align));
    let original = msg
        .content
        .strip_prefix("[guardrail] ")
        .unwrap_or(&msg.content);
    if let Some(target) = error_copy_target(original, acc.lines.len() - start) {
        acc.copy_targets.push(offset_copy_target(target, start));
    }
}

/// Render a single transcript message into `acc`. This is the one canonical
/// per-message renderer; the full and incremental body builders both call it so
/// their output cannot drift (which previously caused subtle text-selection and
/// spacing differences on the incremental path).
pub(super) fn render_message_into(
    ctx: &BodyRenderCtx<'_>,
    acc: &mut BodyAcc,
    msg: &DisplayMessage,
    msg_global_idx: usize,
) {
    let width = ctx.width;
    let centered = ctx.centered;
    let diff_mode = ctx.diff_mode;
    let role = msg.effective_role();
    // Timeline owns progress. Keep successful updates in history for replay,
    // but do not paint another card in chat, even when the sidebar is hidden.
    let progress = !ctx.app.is_some_and(|app| app.is_replay()) && match role {
        "todos" => true,
        "system" => msg.title.as_deref() == Some("Todo completion"),
        "tool" => msg.tool_data.as_ref().map_or_else(
            || messages::is_unpaired_todo_result(&msg.content),
            |tc| tools_ui::canonical_tool_name(&tc.name) == "todo"
                && !tools_ui::ToolStatus::new(Some(tc), &msg.content).failed(),
        ),
        _ => false,
    };
    let message_start = acc.lines.len();
    let mut native = None;
    let folded = !progress && tool_fold::render(ctx, acc, msg_global_idx, &mut native);
    let answer = folded.then(|| tool_fold::answer(msg)).flatten();
    if progress || (folded && answer.is_none())
        || (!acc.tool_run.1
            && (super::super::messages::is_swarm_await_started(msg)
                || super::super::messages::is_routine_swarm_await_result(msg)))
    {
        // Hidden messages still occupy a position in the transcript cache.
        // Without this zero-length boundary, incremental updates compare later
        // messages against the wrong indices and can truncate earlier content.
        acc.segments.push((
            msg.stable_cache_hash(),
            acc.lines.len(),
            acc.raw_plain_lines.len(),
            acc.user_prompt_texts.len(),
        ));
        return;
    }
    let align = default_message_alignment(role, centered);

    if (acc.body_has_content || !acc.lines.is_empty())
        && super::super::messages::needs_message_separator(msg)
    {
        acc.push_blank();
    }

    match role {
        "error" | "system" if let Some(block) = provider_block(msg) => {
            push_provider_block(acc, msg, block, width, centered);
        }
        "user" => {
            let config = &crate::config::config().jarvis;
            let visible = if config.show_exact_request_payload {
                std::borrow::Cow::Borrowed(msg.content.as_str())
            } else {
                msg.user_row_text(config.show_raw_requests)
            };
            acc.user_prompt_texts.push(Arc::from(visible.as_ref()));
            // Only traditional dictation uses transcription tags. Never reinterpret
            // the words or JSON inside a trusted Jarvis row.
            let marked;
            let prompt_text: &str = if msg.is_jarvis_user() {
                &visible
            } else {
                let (text, transcribed) = jcode_session_types::strip_transcription(&visible);
                if transcribed {
                    marked = format!("🎙 {text}");
                    &marked
                } else {
                    &visible
                }
            };
            let start = acc.lines.len();
            if width >= 16 {
                acc.push_blank();
            }
            push_user_prompt_lines(
                &mut acc.lines,
                &mut acc.raw_plain_lines,
                &mut acc.line_raw_overrides,
                &mut acc.line_copy_offsets,
                &mut acc.user_line_indices,
                prompt_text,
                align,
            );
            if width >= 16 {
                // The frame replaces the first-line marker and continuation padding.
                for line in &mut acc.lines[start + 1..] {
                    line.spans.remove(0);
                }
                acc.line_copy_offsets[start + 1..].fill(0);
                acc.push_blank();
                acc.frames.push((start..acc.lines.len(), Style::default().fg(user_color()), " User"));
            }
            if !crate::session::is_attached_image_label_text(&msg.content) {
                let ordinal = acc.anchor_prompt_ordinal;
                acc.anchor_prompt_ordinal += 1;
                if let (Some(app), Some(items)) =
                    (ctx.app, ctx.anchored_images.by_prompt.get(&ordinal))
                {
                    for item in items {
                        let framed = width >= 20;
                        let mut rows = super::super::inline_image_ui::anchored_image_lines(
                            std::slice::from_ref(item),
                            if framed { width - 7 } else { width },
                            ctx.inline_images_visible,
                            &super::super::inline_image_ui::AppExpandLevels(app),
                        ).into_iter();
                        // Replace the outer spacers with the label as title and a bottom edge.
                        let start = acc.lines.len();
                        if framed {
                            rows.next();
                            if rows.as_slice().last().is_some_and(|line| line.width() == 0) {
                                rows.next_back();
                            }
                        }
                        for line in rows {
                            acc.push_auto(line);
                        }
                        if framed {
                            acc.push_blank();
                            acc.frames.push((start..acc.lines.len(), Style::default().fg(dim_color()), ""));
                        }
                    }
                }
            }
        }
        "assistant" => {
            let msg = answer.as_ref().unwrap_or(msg);
            let content_width = width.saturating_sub(4);
            let cached =
                get_cached_message_lines(msg, content_width, diff_mode, render_assistant_message);
            let message_copy_targets = assistant_message_copy_targets(&msg.content, &cached);
            for target in message_copy_targets {
                acc.copy_targets
                    .push(offset_copy_target(target, acc.lines.len()));
            }
            let aux = assistant_aux_data(msg, &cached, content_width, centered, diff_mode, align);
            let content_line_count = aux.content_line_count;
            let logical_plain_lines = &aux.logical_plain_lines;
            let raw_base = acc.raw_plain_lines.len();
            let content_maps = map_display_lines_to_logical_lines(
                &cached[..content_line_count],
                logical_plain_lines,
                raw_base,
            );
            if let Some(maps) = content_maps {
                // Content lines map back into the logical markdown lines for
                // text selection; seed those raws contiguously. Trailing
                // tool-summary lines (idx >= content_line_count) and any line
                // the mapping could not cover fall back to self-raws via
                // `push_auto`, keeping `raw_plain_lines` message-contiguous.
                match Arc::try_unwrap(aux) {
                    Ok(data) => acc.raw_plain_lines.extend(data.logical_plain_lines),
                    Err(shared) => acc
                        .raw_plain_lines
                        .extend(shared.logical_plain_lines.iter().cloned()),
                }
                for (idx, line) in cached.into_iter().enumerate() {
                    let line = align_if_unset(line, align);
                    if let Some(map) = maps.get(idx).copied() {
                        acc.lines.push(line);
                        acc.line_raw_overrides.push(Some(map));
                        acc.line_copy_offsets.push(0);
                    } else {
                        acc.push_auto(line);
                    }
                }
            } else {
                // Logical mapping failed; every display line uses its own plain
                // text as the raw, matching the previous wrap-time fallback but
                // recorded contiguously and in message order.
                for line in cached {
                    acc.push_auto(align_if_unset(line, align));
                }
            }
        }
        "meta" => {
            let content = if msg_global_idx + 1 == ctx.messages.len() {
                if let Some(age) = ctx
                    .app
                    .and_then(super::super::input_ui::last_response_age_for_footer)
                {
                    format!("{} · {}", msg.content, age)
                } else {
                    msg.content.clone()
                }
            } else {
                msg.content.clone()
            };
            let raw_line = acc.raw_plain_lines.len();
            acc.raw_plain_lines.push(content.clone());
            let raw_width = ui::line_display_width(&content);
            // Keep the clock outside the selectable metrics text.
            let prefix = if centered { " " } else { "   " };
            let prefix_width = ui::line_display_width(prefix);
            let line = Line::from(vec![
                Span::styled(prefix, Style::default().fg(dim_color())),
                Span::styled(content, Style::default().fg(dim_color())),
            ])
            .alignment(align);
            // Match the non-user row width in wrap_lines_with_map.
            let row_width = width.saturating_sub(1) as usize;
            acc.lines.push(if raw_width + prefix_width > row_width {
                jcode_tui_render::truncate_line_with_ellipsis_to_width(&line, row_width)
            } else {
                line
            });
            acc.line_raw_overrides.push(Some(WrappedLineMap {
                raw_line,
                start_col: 0,
                end_col: raw_width,
            }));
            acc.line_copy_offsets.push(prefix_width);
        }
        "tool" => {
            let msg = native.as_ref().unwrap_or(msg);
            // Both copy targets and the header need the raw output status. A
            // cache miss should not scan the entire result a second time.
            let status = tools_ui::ToolStatus::new(msg.tool_data.as_ref(), &msg.content);
            let failed = status.failed();
            // Restored batches can retain only the numbered receipt and footer.
            let batch = status.counts.is_some() || msg.tool_data.as_ref()
                .is_some_and(|tc| tools_ui::canonical_tool_name(&tc.name) == "batch");
            let framed = width >= 20
                && (batch || msg.tool_data.as_ref().is_some_and(|tc| tools_ui::is_edit_tool_name(&tc.name)))
                && msg.tool_data.as_ref().is_none_or(|tc| !ctx.anchored_images.by_tool.contains_key(&tc.id));
            // The fold renderer may already have emitted a clickable title.
            // Use it as the top border, or take the native header if it did not.
            let has_title = acc.lines.len() > message_start;
            let start = acc.lines.len() - usize::from(has_title);
            let width = if framed {
                width.saturating_sub(6)
            } else {
                width
            };
            let cached = get_cached_message_lines(msg, width, diff_mode, |msg, width, mode| {
                messages::render_tool_message_with_status(msg, width, mode, &status)
            });
            let skip = usize::from(has_title && (framed || failed || batch || msg.tool_data.as_ref()
                .is_some_and(|tc| tools_ui::is_edit_tool_name(&tc.name))));
            for line in cached.into_iter().skip(skip) {
                acc.push_auto(align_if_unset(line, align));
            }
            if failed && let Some(target) = tool_message_copy_target(msg, acc.lines.len() - start) {
                acc.copy_targets.push(offset_copy_target(target, start));
            }
            push_spawned_member(ctx, acc, msg, 4);
            if !failed {
                for line in todo_change_lines(ctx.messages, msg_global_idx, msg, width) {
                    acc.push_auto(align_if_unset(line, align));
                }
            }
            if let Some(ref tc) = msg.tool_data {
                let is_edit_tool = tools_ui::is_edit_tool_name(&tc.name);
                if is_edit_tool {
                    let file_path = tc
                        .input
                        .get("file_path")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .or_else(|| {
                            tc.input
                                .get("patch_text")
                                .and_then(|v| v.as_str())
                                .and_then(|patch_text| {
                                    match tools_ui::edit_render_name(&tc.name, &tc.input) {
                                        "apply_patch" => {
                                            tools_ui::extract_apply_patch_primary_file(patch_text)
                                        }
                                        "patch" => {
                                            tools_ui::extract_unified_patch_primary_file(patch_text)
                                        }
                                        _ => None,
                                    }
                                })
                        })
                        .unwrap_or_else(|| "unknown".to_string());
                    // Outside the inline modes the diff body is hidden entirely,
                    // so any edit with a diff can be expanded into full inline.
                    let expandable = if diff_mode.is_inline() {
                        messages::edit_tool_inline_diff_is_expandable(tc, &msg.content, width)
                    } else {
                        messages::edit_tool_has_inline_diff(tc, &msg.content)
                    };
                    acc.edit_tool_line_ranges.push((
                        msg_global_idx,
                        file_path,
                        start,
                        acc.lines.len(),
                        expandable,
                    ));
                }
                if let (Some(app), Some(items)) = (ctx.app, ctx.anchored_images.by_tool.get(&tc.id))
                {
                    for line in super::super::inline_image_ui::anchored_image_lines(
                        items,
                        width,
                        ctx.inline_images_visible,
                        &super::super::inline_image_ui::AppExpandLevels(app),
                    ) {
                        acc.push_auto(line);
                    }
                }
            }
            if framed && (batch || acc.lines.len() > start + 1) {
                acc.push_blank();
                acc.frames.push((
                    start..acc.lines.len(),
                    Style::default().fg(dim_color()),
                    "",
                ));
            }
        }
        "system" => {
            let framed =
                width >= 16 && !messages::is_kv_cache_footer(msg) && !msg.content.trim().is_empty();
            let start = acc.lines.len();
            if framed {
                acc.push_blank();
            }
            let content_width = width.saturating_sub(if framed { 6 } else { 4 });
            let cached =
                get_cached_message_lines(msg, content_width, diff_mode, render_system_message);
            for line in cached {
                acc.push_auto(align_if_unset(line, align));
            }
            if framed {
                acc.push_blank();
                acc.frames.push((
                    start..acc.lines.len(),
                    Style::default().fg(dim_color()),
                    if msg.title.as_deref() == Some("Todo completion") {
                        " Tasks"
                    } else {
                        " System"
                    },
                ));
            }
        }
        // Terminal-style clear spacer (Ctrl+L): N blank rows that push the
        // prior transcript up out of the viewport while keeping it in
        // scrollback. The separator blank already pushed above counts toward
        // the requested height.
        "spacer" => {
            let rows: usize = msg.content.trim().parse().unwrap_or(0);
            for _ in 0..rows.saturating_sub(1) {
                acc.push_blank();
            }
        }
        "reasoning" => {
            let content_width = width.saturating_sub(4);
            let cached =
                get_cached_message_lines(msg, content_width, diff_mode, render_reasoning_message);
            for line in cached {
                acc.push_auto(align_if_unset(line, align));
            }
        }
        "background_task" => {
            // Compact completions have one header and, on failure, a diagnostic.
            // Decide after rendering so a promoted bash exit gets the same frame.
            let can_frame = width >= 20 && msg.content.trim_start().starts_with("**Background task** `");
            let content_width = width.saturating_sub(if can_frame { 6 } else { 4 });
            let cached = get_cached_message_lines(
                msg,
                content_width,
                diff_mode,
                render_background_task_message,
            );
            let framed = can_frame && cached.len() == 2;
            let start = acc.lines.len();
            for mut line in cached {
                if framed {
                    // The frame supplies the gutter, including in centered mode.
                    for span in &mut line.spans {
                        let text = span.content.trim_start();
                        if text.len() != span.content.len() {
                            span.content = text.to_owned().into();
                        }
                        if !span.content.is_empty() {
                            break;
                        }
                    }
                }
                acc.push_auto(align_if_unset(line, align));
            }
            if framed {
                acc.push_blank();
                acc.frames.push((start..acc.lines.len(), Style::default().fg(dim_color()), ""));
            }
        }
        "swarm" => {
            let content_width = width.saturating_sub(6);
            let cached =
                get_cached_message_lines(msg, content_width, diff_mode, render_swarm_message);
            let start = acc.lines.len();
            let dm = messages::dm_sender(msg);
            let framed = width >= 16
                && !cached.is_empty()
                && (dm.is_some() || !msg.content.contains("[image:"));
            if framed && dm.is_none() {
                acc.push_blank();
            }
            for line in cached {
                let line = align_if_unset(line, align);
                let plain = ui::line_plain_text(&line);
                let (semantic, prefix_width) = semantic_swarm_line_text(plain.as_str());
                let raw_line = acc.raw_plain_lines.len();
                let raw_width = ui::line_display_width(&semantic);
                acc.raw_plain_lines.push(semantic);
                acc.lines.push(line);
                acc.line_raw_overrides.push(Some(WrappedLineMap {
                    raw_line,
                    start_col: 0,
                    end_col: raw_width,
                }));
                acc.line_copy_offsets.push(prefix_width);
            }
            if framed {
                acc.push_blank();
                let (color, label) = match dm {
                    Some(sender) => (messages::swarm_agent_color(sender), ""),
                    None => (accent_color(), " Agent"),
                };
                acc.frames.push((start..acc.lines.len(), Style::default().fg(color), label));
            }
        }
        "memory" => {
            let border_style = Style::default().fg(rgb(130, 140, 180));
            let text_style = Style::default().fg(dim_color());
            let entries = super::super::memory_ui::parse_memory_display_entries(&msg.content);

            let count = entries.len();
            let tiles = group_into_tiles(entries);

            let header_text = if let Some(title) = &msg.title {
                title.clone()
            } else if count == 1 {
                "🧠 1 memory".to_string()
            } else {
                format!("🧠 {} memories", count)
            };
            let header = Line::from(Span::styled(header_text, border_style)).alignment(align);

            let total_width = if centered {
                (width.saturating_sub(4) as usize).min(120)
            } else {
                width.saturating_sub(2) as usize
            };
            let tile_lines =
                render_memory_tiles(&tiles, total_width, border_style, text_style, Some(header));
            for line in tile_lines {
                acc.push_auto(align_if_unset(line, align));
            }
        }
        "usage" => {
            let content_width = width.saturating_sub(4);
            let cached =
                get_cached_message_lines(msg, content_width, diff_mode, render_usage_message);
            for line in cached {
                acc.push_auto(align_if_unset(line, align));
            }
        }
        "overnight" => {
            let content_width = width.saturating_sub(4);
            let cached = get_cached_message_lines(
                msg,
                content_width,
                diff_mode,
                super::super::messages::render_overnight_message,
            );
            for line in cached {
                acc.push_auto(align_if_unset(line, align));
            }
        }
        "todos" => {
            let start = acc.lines.len();
            let framed = width >= 16;
            if framed {
                acc.push_blank();
            }
            let content_width = width.saturating_sub(if framed { 6 } else { 4 });
            let cached = get_cached_message_lines(
                msg,
                content_width,
                diff_mode,
                super::super::messages::render_todos_message,
            );
            for line in cached {
                acc.push_auto(align_if_unset(line, align));
            }
            if framed {
                acc.push_blank();
                acc.frames.push((
                    start..acc.lines.len(),
                    Style::default().fg(accent_color()),
                    " Tasks",
                ));
            }
        }
        "error" => {
            let error_start_line = acc.lines.len();
            if let Some(target) = error_copy_target(&msg.content, 1) {
                acc.copy_targets
                    .push(offset_copy_target(target, error_start_line));
            }
            // Multi-line diagnostics (cloud failures, error chains) keep one
            // logical line per row instead of collapsing into a single row.
            let prefix = if centered { "✗ " } else { "  ✗ " };
            let continuation = if centered { "  " } else { "    " };
            let prefix_width = unicode_width::UnicodeWidthStr::width(prefix);
            for (index, text) in msg.content.lines().enumerate() {
                let raw_line = acc.raw_plain_lines.len();
                acc.raw_plain_lines.push(text.to_string());
                let raw_width = ui::line_display_width(text);
                acc.lines.push(
                    Line::from(vec![
                        Span::styled(
                            if index == 0 { prefix } else { continuation },
                            Style::default().fg(Color::Red),
                        ),
                        Span::styled(text.to_string(), Style::default().fg(Color::Red)),
                    ])
                    .alignment(align),
                );
                acc.line_raw_overrides.push(Some(WrappedLineMap {
                    raw_line,
                    start_col: 0,
                    end_col: raw_width,
                }));
                acc.line_copy_offsets.push(prefix_width);
            }
        }
        _ => {}
    }

    if matches!(role, "error" | "system" | "account_router")
        && msg.title.as_deref() == Some("Account router")
        && let Some(app) = ctx.app
    {
        let destination = (role == "account_router").then_some(msg.content.as_str());
        for row in header::inline_account_router_lines(app, width, destination) {
            acc.push_auto(row);
        }
    }

    acc.segments.push((
        msg.stable_cache_hash(),
        acc.lines.len(),
        acc.raw_plain_lines.len(),
        acc.user_prompt_texts.len(),
    ));
}
