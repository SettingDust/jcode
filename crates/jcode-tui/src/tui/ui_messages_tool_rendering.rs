//! Tool message rendering.

use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[cfg(test)]
pub(crate) fn render_tool_message(
    msg: &DisplayMessage,
    width: u16,
    diff_mode: crate::config::DiffDisplayMode,
) -> Vec<Line<'static>> {
    render_tool_message_with_status(
        msg,
        width,
        diff_mode,
        &tools_ui::ToolStatus::new(msg.tool_data.as_ref(), &msg.content),
    )
}

pub(crate) fn render_tool_message_with_status(
    msg: &DisplayMessage,
    width: u16,
    diff_mode: crate::config::DiffDisplayMode,
    status: &tools_ui::ToolStatus<'_>,
) -> Vec<Line<'static>> {
    let output_failed = status.failed();
    if !output_failed && let Some(lines) = render_scheduled_tool_message(msg, width) {
        return lines;
    }

    let centered = markdown::center_code_blocks();

    // A restored or remotely mirrored transcript can occasionally retain the
    // todo result while losing its paired ToolCall metadata. Recognize the
    // structured todo payload itself so the full card never disappears merely
    // because that display-only association was unavailable.
    let is_todo_tool = msg
        .tool_data
        .as_ref()
        .is_none_or(|tc| tools_ui::canonical_tool_name(&tc.name) == "todo");
    if is_todo_tool
        && !output_failed
        && let Some(parsed) = parse_todo_tool_output(&msg.content)
    {
        if !parsed.goal_updates.is_empty() || parsed.plan_update.is_some() {
            return render_todo_assessment_updates(
                parsed.plan_update.as_ref(),
                &parsed.goal_updates,
                width,
            );
        }
        // An empty todo read (the model probing the list before planning) has
        // nothing to show. Rendering the "No tasks yet" placeholder card there
        // just adds transcript noise, so collapse it to a compact line.
        if parsed.todos.is_empty() && parsed.goals.is_empty() {
            return vec![Line::from(vec![
                Span::raw("  "),
                Span::styled("todo", Style::default().fg(todo_meta_color())),
                Span::styled("  no tasks", Style::default().fg(dim_color())),
            ])];
        }
        let payload = serde_json::json!({
            "todos": parsed.todos,
            "plan": parsed.plan,
            "goals": parsed.goals,
        })
        .to_string();
        return render_todos_message(
            &DisplayMessage::todos(payload),
            width,
            crate::config::DiffDisplayMode::Off,
        );
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    // A restored error is still actionable even if its ToolCall was lost.
    // Give it a real row (and copy target) without inventing any arguments.
    let fallback;
    let tc = match &msg.tool_data {
        Some(tc) => tc,
        None if output_failed || status.counts.is_some() => {
            fallback = ToolCall {
                name: "tool".into(),
                ..Default::default()
            };
            &fallback
        }
        None => return lines,
    };

    let token_badge = tool_output_token_badge(&msg.content);
    let usage_label =
        || tools_ui::tool_usage_label(&token_badge.label, msg.duration_secs, &msg.content);

    if tools_ui::is_memory_store_tool(tc) && !output_failed {
        let content = tc
            .input
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let category = tc
            .input
            .get("category")
            .and_then(|v| v.as_str())
            .or_else(|| tc.input.get("tag").and_then(|v| v.as_str()))
            .unwrap_or("fact");
        let title = format!("🧠 saved ({}) · {}", category, usage_label());
        let border_style = Style::default().fg(rgb(255, 200, 100));
        let text_style = Style::default().fg(dim_color());
        let max_box = (width.saturating_sub(4) as usize).min(72);
        let inner_width = max_box.saturating_sub(4);

        let mut box_content: Vec<Line<'static>> = Vec::new();
        let text_display_width = unicode_width::UnicodeWidthStr::width(content);
        if text_display_width <= inner_width {
            box_content.push(Line::from(Span::styled(content.to_string(), text_style)));
        } else {
            for chunk in split_by_display_width(content, inner_width) {
                box_content.push(Line::from(Span::styled(chunk, text_style)));
            }
        }

        let box_lines = render_rounded_box(&title, box_content, max_box, border_style);
        for line in box_lines {
            lines.push(line);
        }
        if centered {
            left_pad_lines_for_centered_mode(&mut lines, width);
        }
        return lines;
    }

    if tools_ui::is_memory_recall_tool(tc) && !output_failed {
        let border_style = Style::default().fg(rgb(150, 180, 255));
        let text_style = Style::default().fg(dim_color());

        let mut entries: Vec<(String, String)> = Vec::new();
        for line in msg.content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("- [")
                && let Some(rest) = trimmed.strip_prefix("- [")
                && let Some(bracket_end) = rest.find(']')
            {
                let cat = rest[..bracket_end].to_string();
                let content = rest[bracket_end + 1..].trim();
                let content = if let Some(tag_start) = content.rfind(" [") {
                    content[..tag_start].trim()
                } else {
                    content
                };
                entries.push((cat, content.to_string()));
            }
        }

        if !entries.is_empty() {
            let count = entries.len();
            let tiles = group_into_tiles(entries);
            let header_text = format!(
                "🧠 recalled {} memor{} · {}",
                count,
                if count == 1 { "y" } else { "ies" },
                usage_label()
            );
            let header = Line::from(Span::styled(header_text, border_style));
            let total_width = (width.saturating_sub(4) as usize).min(120);
            let tile_lines =
                render_memory_tiles(&tiles, total_width, border_style, text_style, Some(header));
            for line in tile_lines {
                lines.push(line);
            }
            if centered {
                left_pad_lines_for_centered_mode(&mut lines, width);
            }
            return lines;
        }
    }

    let batch_counts = status.counts;
    let is_partial_batch = output_failed && batch_counts.is_some_and(|counts| counts.succeeded > 0);
    let is_error = output_failed && !is_partial_batch;

    let is_edit_tool = tools_ui::is_edit_tool_name(&tc.name);
    let (icon, icon_color) = if is_partial_batch {
        ("⚠", rgb(214, 184, 92))
    } else if is_error {
        ("✗", rgb(220, 100, 100))
    } else if status.children.iter().any(|child| child.missing_status()) {
        ("?", dim_color())
    } else if is_edit_tool {
        ("", rgb(100, 180, 100))
    } else {
        ("✓", rgb(100, 180, 100))
    };

    let (additions, deletions) = if is_edit_tool {
        diff_change_counts_for_tool(tc, &msg.content)
    } else {
        (0, 0)
    };
    let has_diff_changes = additions > 0 || deletions > 0;
    let has_inline_diff = is_edit_tool
        && diff_mode.is_inline()
        && (has_diff_changes || !is_error)
        && edit_tool_has_inline_diff(tc, &msg.content);
    let show_header_diff_counts = has_diff_changes && !has_inline_diff;

    let block_width = if centered {
        super::super::centered_content_block_width(width, 96)
    } else {
        width as usize
    };
    let row_width = block_width.saturating_sub(1);
    let token_suffix = tools_ui::tool_usage_suffix(
        token_badge.label,
        token_badge.color,
        msg.duration_secs,
        &msg.content,
    );
    let display_name = if batch_counts.is_some() {
        "batch".to_string()
    } else {
        tools_ui::resolve_display_tool_name(&tc.name).to_string()
    };
    let intent = tc
        .intent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // The default compact row shows just the intent. Do not measure and
    // format a command, path or arguments only to discard them. The inline
    // diff also carries the path unless the edit failed.
    let show_summary = (intent.is_none() || is_partial_batch || tools_ui::show_tool_call_details())
        && (!has_inline_diff || is_error);
    let summary = if !show_summary {
        String::new()
    } else if let Some(counts) = batch_counts {
        if counts.failed > 0 {
            if counts.succeeded == 0 {
                format!("{}/{} failed", counts.failed, counts.total())
            } else {
                format!("{}/{} succeeded", counts.succeeded, counts.total())
            }
        } else if counts.total() == 1 {
            "1 call".to_string()
        } else {
            format!("{} calls", counts.total())
        }
    } else {
        let base_prefix = format!("  {} {} ", icon, display_name);
        let edit_suffix_width = if show_header_diff_counts {
            UnicodeWidthStr::width(format!(" (+{} -{})", additions, deletions).as_str())
        } else {
            0
        };
        let reserved_summary_width = row_width
            .saturating_sub(UnicodeWidthStr::width(base_prefix.as_str()))
            .saturating_sub(token_suffix.width())
            .saturating_sub(edit_suffix_width);
        let intent_reserved_width = intent
            .map(|intent| UnicodeWidthStr::width(intent).saturating_add(3))
            .unwrap_or(0)
            .min(reserved_summary_width.saturating_sub(8));
        let technical_summary_width = reserved_summary_width.saturating_sub(intent_reserved_width);

        if tc.name == "subagent"
            && let Some(title) = msg
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
        {
            super::super::line_plain_text(&super::super::truncate_line_with_ellipsis_to_width(
                &Line::from(title.to_string()),
                technical_summary_width,
            ))
        } else {
            tools_ui::get_tool_summary_with_budget(tc, 50, Some(technical_summary_width))
        }
    };

    let mut tool_line = vec![
        Span::styled(format!("  {} ", icon), Style::default().fg(icon_color)),
        Span::styled(display_name, Style::default().fg(tool_color())),
    ];
    if let Some(intent) = intent {
        tool_line.push(Span::styled(" · ", Style::default().fg(dim_color())));
        tool_line.push(Span::styled(
            intent.to_string(),
            Style::default().fg(tool_color()),
        ));
        if !summary.is_empty() && summary != intent {
            tool_line.push(Span::styled(" · ", Style::default().fg(dim_color())));
            tool_line.push(Span::styled(summary, Style::default().fg(dim_color())));
        }
    } else if !summary.is_empty() {
        tool_line.push(Span::styled(
            format!(" {}", summary),
            Style::default().fg(dim_color()),
        ));
    }
    if show_header_diff_counts {
        tool_line.push(Span::styled(" (", Style::default().fg(dim_color())));
        tool_line.push(Span::styled(
            format!("+{}", additions),
            Style::default().fg(diff_add_color()),
        ));
        tool_line.push(Span::styled(" ", Style::default().fg(dim_color())));
        tool_line.push(Span::styled(
            format!("-{}", deletions),
            Style::default().fg(diff_del_color()),
        ));
        tool_line.push(Span::styled(")", Style::default().fg(dim_color())));
    }
    let rendered_tool_line =
        tools_ui::tool_header(&Line::from(tool_line), &token_suffix, row_width);
    lines.push(rendered_tool_line);
    // This is the requested speech, not confirmation that the player ran.
    if tools_ui::canonical_tool_name(&tc.name) == "speak"
        && let Some(text) = tc.input.get("text").and_then(|v| v.as_str())
        && row_width > 2
    {
        let plain = crate::message::strip_ansi_escape_sequences(text);
        for paragraph in plain.lines() {
            let clean: String = paragraph.chars().filter(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
            for mut row in markdown::wrap_line(Line::from(clean), row_width as usize - 2) {
                row.spans
                    .insert(0, Span::styled("│ ", Style::default().fg(dim_color())));
                lines.push(row);
            }
        }
    }
    if let Some(reason) = status.failure.as_deref() {
        lines.push(compact_failure_line(reason, row_width, 2));
        // A partial batch has both an outer warning and usable child receipts.
        if status.children.is_empty() {
            if centered {
                super::super::left_pad_lines_to_block_width(&mut lines, width, block_width);
            }
            return lines;
        }
    }
    if let Some(draft_lines) = render_gmail_draft_card(tc, &msg.content, is_error, row_width) {
        lines.extend(draft_lines);
    }

    // Optionally render the full agentgrep search output inline in the
    // transcript. Gated behind `display.show_agentgrep_output` (default false)
    // so most users keep the compact one-line summary.
    if tools_ui::canonical_tool_name(&tc.name) == "agentgrep"
        && crate::config::config().display.show_agentgrep_output
        && !msg.content.trim().is_empty()
    {
        for line in render_agentgrep_output_body(&msg.content, row_width) {
            lines.push(line);
        }
    }

    // Fallback command preview on a second line only when the row has no
    // intent. With an intent present, the command summary is inline-only: it
    // shows on the tool row when it fits and is dropped otherwise, never
    // spilling onto a second line.
    if tools_ui::canonical_tool_name(&tc.name) == "bash"
        && intent.is_none()
        && !lines[0].spans.iter().any(|span| span.content.contains('$'))
        && let Some(command) = tc.input.get("command").and_then(|v| v.as_str())
    {
        let detail_width = row_width.saturating_sub(4).max(1);
        let command_detail = tools_ui::get_tool_summary_with_budget(tc, 80, Some(detail_width));
        if !command_detail.trim().is_empty() {
            let detail_line = Line::from(vec![
                Span::raw("    "),
                Span::styled(command_detail, Style::default().fg(dim_color())),
            ]);
            lines.push(super::super::truncate_line_with_ellipsis_to_width(
                &detail_line,
                row_width,
            ));
        } else if !command.trim().is_empty() {
            let fallback = format!("$ {}", command.trim());
            let detail_line = Line::from(vec![
                Span::raw("    "),
                Span::styled(fallback, Style::default().fg(dim_color())),
            ]);
            lines.push(super::super::truncate_line_with_ellipsis_to_width(
                &detail_line,
                row_width,
            ));
        }
    }

    if tools_ui::canonical_tool_name(&tc.name) == "bash"
        && tools_ui::show_bash_output()
        && msg.content.trim() != "Command completed successfully (no output)"
    {
        const MAX_COLLAPSED_OUTPUT_LINES: usize = 3;
        let output_lines = msg.content.lines().filter(|line| !line.trim().is_empty());
        let total = output_lines.clone().count();
        for output in output_lines.skip(total.saturating_sub(MAX_COLLAPSED_OUTPUT_LINES)) {
            let output_line = Line::from(vec![
                Span::raw("      "),
                Span::styled(output.to_string(), Style::default().fg(dim_color())),
            ]);
            lines.push(super::super::truncate_line_with_ellipsis_to_width(
                &output_line,
                row_width,
            ));
        }
    }

    if !status.children.is_empty() {
        let all_failed = batch_counts.is_some_and(|counts| {
            counts.failed > 0 && counts.succeeded == 0 && counts.total() == status.children.len()
        });
        for child in &status.children {
            let params = tools_ui::batch_subcall_params(child.input);
            let intent = tools_ui::batch_subcall_intent(child.input, &params);

            let sub_tc = ToolCall {
                id: String::new(),
                name: tools_ui::resolve_display_tool_name(child.name).to_string(),
                input: params,
                intent,
                thought_signature: None,
            };

            let sub_result = child.output;
            let failure = child.failure.as_deref();
            let sub_errored = failure.is_some() || all_failed;
            let (sub_icon, sub_icon_color) = if sub_errored {
                ("✗", rgb(220, 100, 100))
            } else if child.missing_status() {
                ("?", dim_color())
            } else if tools_ui::is_edit_tool_name(&sub_tc.name) {
                ("", rgb(100, 180, 100))
            } else {
                ("✓", rgb(100, 180, 100))
            };

            lines.push(tools_ui::render_batch_subcall_line(
                &sub_tc,
                sub_icon,
                sub_icon_color,
                50,
                Some(row_width),
                sub_result,
            ));

            if sub_errored {
                lines.push(compact_failure_line(
                    failure.unwrap_or("Batch did not return a diagnostic for this call"),
                    row_width,
                    4,
                ));
                continue;
            }

            if let Some(result) = sub_result
                && let Some(mut draft_lines) = render_gmail_draft_card(
                    &sub_tc,
                    result,
                    sub_errored,
                    row_width.saturating_sub(4),
                )
            {
                for line in &mut draft_lines {
                    line.spans.insert(0, Span::raw("    "));
                }
                lines.extend(draft_lines);
            }

            if tools_ui::canonical_tool_name(&sub_tc.name) == "todo"
                && !sub_errored
                && let Some(result) = sub_result
                && let Some(parsed) = parse_todo_tool_output(result)
            {
                let nested_width = row_width.saturating_sub(4).max(1).min(u16::MAX as usize) as u16;
                let mut todo_lines =
                    if parsed.goal_updates.is_empty() && parsed.plan_update.is_none() {
                        let payload = serde_json::json!({
                            "todos": parsed.todos,
                            "plan": parsed.plan,
                            "goals": parsed.goals,
                        })
                        .to_string();
                        render_todos_message(
                            &DisplayMessage::todos(payload),
                            nested_width,
                            crate::config::DiffDisplayMode::Off,
                        )
                    } else {
                        render_todo_assessment_updates(
                            parsed.plan_update.as_ref(),
                            &parsed.goal_updates,
                            nested_width,
                        )
                    };
                for line in &mut todo_lines {
                    line.spans.insert(0, Span::raw("    "));
                }
                lines.extend(todo_lines);
            }
        }
    }

    if diff_mode.is_inline()
        && is_edit_tool
        && let Some(change_lines) = edit_tool_inline_diff_lines(tc, &msg.content)
    {
        let full_inline = diff_mode.is_full_inline();
        let file_path_for_ext = tc
            .input
            .get("file_path")
            .or_else(|| tc.input.get("path"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| {
                tc.input
                    .get("patch_text")
                    .and_then(|v| v.as_str())
                    .and_then(
                        |patch_text| match tools_ui::edit_render_name(&tc.name, &tc.input) {
                            "apply_patch" => tools_ui::extract_apply_patch_primary_file(patch_text),
                            "patch" => tools_ui::extract_unified_patch_primary_file(patch_text),
                            _ => None,
                        },
                    )
            });
        const MAX_DIFF_LINES: usize = MAX_INLINE_DIFF_LINES;
        let total_changes = change_lines.len();
        let additions = change_lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Add)
            .count();
        let deletions = change_lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Del)
            .count();

        let truncated = !full_inline && total_changes > MAX_DIFF_LINES;
        let half = MAX_DIFF_LINES / 2;
        let partners = diff_partners(&change_lines);
        let diff_file_path =
            |line: &ParsedDiffLine| line.file_path.clone().or_else(|| file_path_for_ext.clone());
        let first_file_path = change_lines.first().and_then(|line| diff_file_path(line));
        lines.push(inline_diff_header(
            "╭─",
            Some((additions, deletions)),
            first_file_path.as_deref(),
            row_width,
        ));

        let mut previous_file_path = first_file_path;
        let number_width = change_lines
            .iter()
            .map(|line| line.prefix.trim().trim_end_matches(['+', '-']).len())
            .max()
            .unwrap_or(0);

        for (i, line) in change_lines.iter().enumerate() {
            if truncated && (half..total_changes - half).contains(&i) {
                if i == half {
                    let skipped = total_changes - half * 2;
                    let hint = format!("│ ... {skipped} more changes ...");
                    let hint = if hint.width() <= row_width {
                        hint
                    } else {
                        format!("│ … {skipped} …")
                    };
                    lines.push(super::super::truncate_line_with_ellipsis_to_width(
                        &Line::from(Span::styled(hint, Style::default().fg(dim_color()))),
                        row_width,
                    ));
                }
                continue;
            }
            let current_file_path = diff_file_path(line);
            if i > 0 && current_file_path != previous_file_path {
                lines.push(inline_diff_header(
                    "├─",
                    None,
                    current_file_path.as_deref(),
                    row_width,
                ));
            }
            previous_file_path = current_file_path.clone();

            let ext = current_file_path
                .as_deref()
                .and_then(|p| std::path::Path::new(p).extension())
                .and_then(|e| e.to_str());
            let partner = partners[i].map(|index| &change_lines[index]);
            // Never let a split row pull a hidden change across the fold.
            if !truncated
                && row_width >= 80
                && let Some(other) = partner
            {
                if line.kind == DiffLineKind::Del {
                    lines.extend(paired_diff_rows(
                        line,
                        other,
                        ext,
                        number_width,
                        row_width,
                    ));
                }
            } else if full_inline {
                lines.extend(expanded_diff_row(
                    line,
                    partner,
                    ext,
                    number_width,
                    row_width,
                ));
            } else {
                lines.push(compact_diff_row(line, partner, ext, row_width));
            }
        }

        let footer = "╰─";
        lines.push(
            super::super::truncate_line_with_ellipsis_to_width(
                &Line::from(Span::styled(footer, Style::default().fg(dim_color()))),
                width as usize,
            )
            .alignment(ratatui::layout::Alignment::Left),
        );
    }

    if centered {
        super::super::left_pad_lines_to_block_width(&mut lines, width, block_width);
    }

    lines
}

// Match deletion and insertion runs by position within a single hunk.
fn diff_partners(lines: &[ParsedDiffLine]) -> Vec<Option<usize>> {
    let mut partners = vec![None; lines.len()];
    let mut start = 0;
    while start < lines.len() {
        let mut end = start + 1;
        while end < lines.len()
            && !lines[end].starts_block
            && lines[end].file_path == lines[start].file_path
            && !(lines[end - 1].kind == DiffLineKind::Add && lines[end].kind == DiffLineKind::Del)
        {
            end += 1;
        }
        let middle = start + lines[start..end].partition_point(|l| l.kind == DiffLineKind::Del);
        for (old, new) in (start..middle).zip(middle..end) {
            partners[old] = Some(new);
            partners[new] = Some(old);
        }
        start = end;
    }
    partners
}

fn paired_diff_rows(
    old: &ParsedDiffLine,
    new: &ParsedDiffLine,
    ext: Option<&str>,
    number_width: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let pane = width / 2;
    let mut rows = expanded_diff_row(old, Some(new), ext, number_width, pane);
    let right = expanded_diff_row(new, Some(old), ext, number_width, width - pane);
    rows.resize_with(rows.len().max(right.len()), || {
        Line::default().alignment(Alignment::Left)
    });
    for (left, mut right) in rows.iter_mut().zip(right) {
        let padding = pane.saturating_sub(left.width());
        left.spans.push(Span::raw(" ".repeat(padding)));
        left.spans.append(&mut right.spans);
    }
    rows
}

fn compact_diff_row(
    line: &ParsedDiffLine,
    partner: Option<&ParsedDiffLine>,
    ext: Option<&str>,
    width: usize,
) -> Line<'static> {
    let color = if line.kind == DiffLineKind::Add {
        diff_add_color()
    } else {
        diff_del_color()
    };
    let mut row = Line::from(vec![
        Span::styled("│ ", Style::default().fg(color)),
        Span::styled(line.prefix.clone(), Style::default().fg(color).bold()),
    ]);
    let source = diff_source(&line.content);
    let available = width.saturating_sub(row.width());
    let clipped = source.width() > available;
    let mut visible = source.as_ref();
    if clipped {
        let mut cells = 0;
        for (i, cluster) in source.grapheme_indices(true) {
            cells += cluster.width();
            if cells >= available {
                visible = &source[..i];
                break;
            }
        }
    }
    row.spans
        .extend(diff_spans(&source, visible, partner, ext, color));
    if clipped {
        row.spans
            .push(Span::styled("…", Style::default().fg(dim_color())));
    }
    super::super::truncate_line_with_ellipsis_to_width(&row, width).alignment(Alignment::Left)
}

pub(super) fn diff_source(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\t') {
        return text.into();
    }
    let mut source = String::new();
    let mut column = 0;
    for cluster in text.graphemes(true) {
        if cluster == "\t" {
            let spaces = 4 - column % 4;
            source.push_str(&" ".repeat(spaces));
            column += spaces;
        } else {
            source.push_str(cluster);
            column += cluster.width();
        }
    }
    source.into()
}

fn changed_ranges(source: &str, other: &str) -> Vec<std::ops::Range<usize>> {
    // Bound work on minified files, retaining the common ends on long rows.
    let mut left = source.graphemes(true);
    let mut right = other.graphemes(true);
    while let (Some(a), Some(b)) = (left.clone().next(), right.clone().next()) {
        if a != b {
            break;
        }
        left.next();
        right.next();
    }
    let start = source.len() - left.as_str().len();
    while let (Some(a), Some(b)) = (left.clone().next_back(), right.clone().next_back()) {
        if a != b {
            break;
        }
        left.next_back();
        right.next_back();
    }
    let len = left.as_str().len();
    if len == 0 {
        return vec![];
    }
    if len + right.as_str().len() > 1024 {
        return vec![start..start + len];
    }
    let a: Vec<_> = left.collect();
    let b: Vec<_> = right.collect();
    let mut offsets = vec![start];
    for cluster in &a {
        offsets.push(offsets.last().unwrap() + cluster.len());
    }
    let diff = similar::TextDiff::from_slices(&a, &b);
    diff.ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal)
        .map(|op| op.old_range())
        .filter(|r| !r.is_empty())
        .map(|r| offsets[r.start]..offsets[r.end])
        .collect()
}

fn diff_spans(
    source: &str,
    visible: &str,
    partner: Option<&ParsedDiffLine>,
    ext: Option<&str>,
    color: Color,
) -> Vec<Span<'static>> {
    let ranges = partner
        .map(|p| changed_ranges(source, &diff_source(&p.content)))
        .unwrap_or_default();
    let (base, emphasis) = if color == diff_add_color() {
        (Color::Rgb(23, 47, 39), Color::Rgb(35, 102, 65))
    } else {
        (Color::Rgb(54, 32, 39), Color::Rgb(124, 46, 58))
    };
    let mut ranges = ranges.into_iter().peekable();
    let mut offset = 0;
    let mut result = Vec::new();
    for span in markdown::highlight_line(visible, ext) {
        let end = offset + span.content.len();
        let style = tint_span_with_diff_color(span, color).style.bg(base);
        while offset < end {
            while ranges.peek().is_some_and(|r| r.end <= offset) {
                ranges.next();
            }
            let (stop, style) = match ranges.peek() {
                Some(r) if r.start <= offset => (end.min(r.end), style.bg(emphasis).bold()),
                Some(r) => (end.min(r.start), style),
                None => (end, style),
            };
            result.push(Span::styled(visible[offset..stop].to_owned(), style));
            offset = stop;
        }
    }
    result
}

pub(super) fn expanded_diff_row(
    line: &ParsedDiffLine,
    partner: Option<&ParsedDiffLine>,
    file_ext: Option<&str>,
    number_width: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let dim = Style::default().fg(dim_color());
    let color = if line.kind == DiffLineKind::Add {
        diff_add_color()
    } else {
        diff_del_color()
    };
    let sign = if line.kind == DiffLineKind::Add {
        "+"
    } else {
        "-"
    };
    let number = line.prefix.trim().trim_end_matches(['+', '-']);
    let gutter = vec![
        Span::styled(format!("│ {number:>number_width$} "), dim),
        Span::styled(format!("{sign} "), Style::default().fg(color)),
    ];
    let gutter_width = number_width + 5;
    // Leave room for a wide source character even on very narrow terminals.
    if width < gutter_width + 2 {
        return vec![super::super::truncate_line_with_ellipsis_to_width(
            &Line::from(gutter),
            width,
        )];
    }
    let content_width = width - gutter_width;
    let mut rows = Vec::new();
    let mut spans = gutter;
    let mut used = 0;
    let source = diff_source(&line.content);
    for span in diff_spans(&source, &source, partner, file_ext, color) {
        let mut text = String::new();
        for ch in span.content.graphemes(true) {
            let cells = ch.width();
            if used + cells > content_width {
                if !text.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut text), span.style));
                }
                rows.push(Line::from(std::mem::take(&mut spans)).alignment(Alignment::Left));
                spans.push(Span::styled(format!("│ {:>number_width$} ↪ ", ""), dim));
                used = 0;
            }
            text.push_str(ch);
            used += cells;
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, span.style));
        }
    }
    rows.push(Line::from(spans).alignment(Alignment::Left));
    rows
}

#[cfg(test)]
mod diff_tests {
    use super::*;

    #[test]
    fn changes_keep_graphemes_and_separate_unchanged_islands() {
        for (source, other, expected) in [
            ("a界é👩‍💻z", "a文é👨‍💻z", "界👩‍💻"),
            ("ae\u{301}b", "aeb", "e\u{301}"),
            ("a旧b旧c", "a新b新c", "旧旧"),
            ("abc", "ac", "b"),
            ("ac", "abc", ""),
            ("", "界", ""),
            ("界", "", "界"),
        ] {
            let actual: String = changed_ranges(source, other)
                .into_iter()
                .map(|r| &source[r])
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn partners_stop_at_file_hunk_and_context_boundaries() {
        let lines = collect_diff_lines(
            "*** Update File: a.rs\n-old\n*** Update File: b.rs\n+new\n-first\n-second\n+replacement\n@@\n-end\n context\n+start",
        );
        assert_eq!(
            diff_partners(&lines),
            vec![None, None, Some(4), None, Some(2), None, None]
        );
    }

    #[test]
    fn both_panes_emphasize_only_changed_source() {
        let lines = collect_diff_lines("9- let x = 41;\n9+ let x = 42;");
        let rows = paired_diff_rows(&lines[0], &lines[1], Some("rs"), 1, 120);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].width() <= 120);
        let emphasized: String = rows[0]
            .spans
            .iter()
            .filter(|s| s.style.add_modifier.contains(Modifier::BOLD))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(emphasized, "12");
    }

    #[test]
    fn long_chinese_pairs_wrap_independently_at_display_columns() {
        let lines = collect_diff_lines(&format!("9- {}\n9+ {}x", "旧".repeat(24), "新".repeat(51)));
        for width in [99, 100, 101] {
            let rows = paired_diff_rows(&lines[0], &lines[1], None, 1, width);
            assert_eq!(rows.len(), 3);
            for row in &rows {
                assert!(row.width() <= width);
                let text = row.to_string();
                let (left, _) = text.rsplit_once("│").unwrap();
                assert_eq!(left.width(), width / 2);
            }
            let text = rows.iter().map(ToString::to_string).collect::<String>();
            assert_eq!(text.matches("旧").count(), 24);
            assert_eq!(text.matches("新").count(), 51);
            assert!(text.ends_with("x"));
        }
    }

    #[test]
    fn compact_and_expanded_rows_keep_emoji_whole() {
        let lines = collect_diff_lines("1- a👩‍💻界z\n1+ a👨‍💻界z");
        for width in 1..18 {
            let mut rows = expanded_diff_row(&lines[0], Some(&lines[1]), None, 1, width);
            rows.push(compact_diff_row(&lines[0], Some(&lines[1]), None, width));
            for row in rows {
                assert!(row.width() <= width);
                let text = row.to_string();
                assert!(!text.contains('👩') || text.contains("👩‍💻"));
            }
        }
    }
}
