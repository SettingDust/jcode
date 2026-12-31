use super::*;
use jcode_tui_render::truncate_line_with_ellipsis_to_width as fit;
use jcode_tui_style::theme::{error_color, info_color, success_color, warning_color};

// A live agent repaints frequently even when the sidebar is unchanged.
// Keep a single layout per render thread and invalidate on resize or content change.
type Layout = (Vec<Line<'static>>, usize);
use crate::tui::TimelineTasks;
struct TimelineLayout {
    plan: Option<TimelineTasks>,
    skip: usize,
    rows: Layout,
    owners: Vec<Option<usize>>,
}
thread_local! {
    static LAST_LAYOUT: std::cell::RefCell<Option<(usize,String,[Color;7],std::rc::Rc<TimelineLayout>)>> = const { std::cell::RefCell::new(None) };
    static HITS: std::cell::RefCell<Option<(Rect, Vec<Option<usize>>)>> = const { std::cell::RefCell::new(None) };
    static HOVER: std::cell::Cell<Option<(u16, u16)>> = const { std::cell::Cell::new(None) };
}
pub(crate) fn clear_timeline_hits() {
    if super::super::secondary_render_active() {
        return;
    }
    HITS.with(|hits| {
        // A frame without a timeline (closed or switched pane) ends hover.
        if hits.take().is_none() {
            HOVER.with(|hover| hover.set(None));
        }
    });
}
pub(crate) fn timeline_node_at(x: u16, y: u16) -> Option<usize> {
    HITS.with(|hits| {
        let hits = hits.borrow();
        let (area, owners) = hits.as_ref()?;
        owner_at(*area, owners, x, y)
    })
}
fn owner_at(area: Rect, owners: &[Option<usize>], x: u16, y: u16) -> Option<usize> {
    if !area.contains((x, y).into()) {
        return None;
    }
    *owners.get(usize::from(y - area.y))?
}
pub(crate) fn set_timeline_hover(point: Option<(u16, u16)>) -> bool {
    // Preserve the physical pointer location across scroll and reflow. Redraw only
    // when it crosses a work boundary, not for each cell of a wrapped title.
    let hit = |(x, y)| timeline_node_at(x, y);
    let next = point.and_then(hit);
    HOVER.with(|hover| {
        let old = hover.replace(point.filter(|_| next.is_some()));
        old.and_then(hit) != next
    })
}
fn rail_style(selected: bool) -> Style {
    if selected {
        Style::default()
            .fg(accent_color())
            .add_modifier(ratatui::style::Modifier::BOLD)
    } else {
        Style::default().fg(dim_color())
    }
}
fn publish_work_rows(body: Rect, visible: &mut [Line<'static>], owners: Vec<Option<usize>>) {
    if super::super::secondary_render_active() {
        return;
    }
    let index = HOVER.with(|hover| {
        let (x, y) = hover.get()?;
        let owner = owner_at(body, &owners, x, y);
        if owner.is_none() {
            hover.set(None);
        }
        owner
    });
    if let Some(index) = index {
        for (line, owner) in visible.iter_mut().zip(&owners) {
            if *owner != Some(index) {
                continue;
            }
            let mut spans = line.spans.iter_mut();
            if let Some(edge) = spans.next()
                && !edge
                    .style
                    .add_modifier
                    .contains(ratatui::style::Modifier::BOLD)
            {
                edge.style = edge.style.fg(header_icon_color());
                let stamp = match edge.content.as_ref() {
                    "  " => spans.next(),
                    " " => spans.nth(1), // Skip the status mark on compact rows.
                    _ => None,
                };
                if let Some(stamp) = stamp {
                    stamp.style = stamp.style.fg(header_icon_color());
                }
            }
        }
    }
    HITS.with(|hits| {
        hits.replace(Some((body, owners)));
    });
}
#[cfg(test)]
fn layout(content: &str, width: usize) -> std::rc::Rc<TimelineLayout> {
    panel_layout(content, width, None, 0)
}
fn panel_layout(
    content: &str,
    width: usize,
    plan: Option<&TimelineTasks>,
    skip: usize,
) -> std::rc::Rc<TimelineLayout> {
    let palette = [
        accent_color(),
        dim_color(),
        tool_color(),
        success_color(),
        warning_color(),
        error_color(),
        info_color(),
    ];
    LAST_LAYOUT.with(|cache| {
        if let Some((w, text, colors, previous)) = cache.borrow().as_ref()
            && *colors == palette
            && *w == width
            && text == content
            && previous.plan.as_ref() == plan
            && previous.skip == skip
        {
            return previous.clone();
        }
        let mut owners = Vec::new();
        let rows = rows_with_owners(content, width, &mut owners, plan, skip);
        owners.resize(rows.0.len(), None);
        let next = std::rc::Rc::new(TimelineLayout {
            rows,
            owners,
            plan: plan.cloned(),
            skip,
        });
        if content.len() <= 128 * 1024 {
            cache.replace(Some((width, content.to_owned(), palette, next.clone())));
        }
        next
    })
}

fn columns(left: Line<'static>, right: &str, color: Color, width: usize) -> Line<'static> {
    if right.is_empty() || width < 12 {
        return fit(&left, width);
    }
    let suffix = fit(
        &Line::from(Span::styled(right.to_owned(), Style::default().fg(color))),
        width.saturating_sub(9).min(width / 2),
    );
    let mut line = fit(&left, width.saturating_sub(suffix.width() + 1));
    line.spans.push(Span::raw(
        " ".repeat(width.saturating_sub(line.width() + suffix.width())),
    ));
    line.spans.extend(suffix.spans);
    line
}

fn work_columns(mut left: Line<'static>, right: &str, color: Color, width: usize) -> Line<'static> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let reserve = if right.is_empty() || width < 12 {
        0
    } else {
        right.width().min(width / 2).min(width - 9) + 1
    };
    let available = width.saturating_sub(reserve);
    let total = left.width();
    if total > available
        && let Some(title) = left.spans.last_mut()
    {
        let budget = available.saturating_sub(total - title.width());
        let text = title.content.as_ref();
        let tail_budget = budget.saturating_sub(3).min(16);
        let mut tail = text.len();
        for (i, _) in text.grapheme_indices(true).rev() {
            if text[i..].width() > tail_budget {
                break;
            }
            tail = i;
        }
        if text[tail..].starts_with("通过") && text[..tail].ends_with(['未', '不']) {
            tail -= '未'.len_utf8();
        }
        let suffix = &text[tail..];
        let lower = suffix.to_ascii_lowercase();
        if [
            "失败",
            "通过",
            "受阻",
            "超时",
            "未通过",
            "已部署",
            "未部署",
            "回滚",
            "回退",
            "恢复",
            "已生效",
            "未生效",
            "已完成",
            "待确认",
            "未完成",
            "fail",
            "pass",
            "error",
        ]
        .iter()
        .any(|word| lower.contains(*word))
        {
            let head = fit(
                &Line::from(text[..tail].to_owned()),
                budget - suffix.width(),
            );
            title.content = format!("{head}{suffix}").into();
        }
    }
    columns(left, right, color, width)
}

fn task_label(symbol: &str) -> &str {
    match symbol {
        "\u{eba4}" => "完成",
        "\u{ea87}" => "失败",
        "\u{ea6c}" => "注意",
        "⊘" => "受阻",
        "\u{f4e3}" => "等待",
        "\u{eabc}" => "待办",
        "\u{ea76}" => "取消",
        "\u{f192}" => "进行中",
        "\u{f111}" => "任务",
        _ => symbol,
    }
}

fn node_row(left: &str, right: &str, active: bool, width: usize) -> Option<Line<'static>> {
    let offset = left.char_indices().nth(4)?.0;
    let (rail, body) = left.split_at(offset);
    if !matches!(
        rail.trim(),
        "" | "╭─" | "╭─›" | "╰─›" | "╰─│" | "│" | "│ ›" | "│ │" | "›" | "╭─│"
    ) {
        return None;
    }
    let mut spans = vec![Span::styled(
        rail.to_owned(),
        Style::default().fg(accent_color()),
    )];
    let mut rest = body;
    let mut lane = None;
    let mut status = dim_color();
    let palette = [accent_color(), tool_color(), success_color(), info_color()];
    for (i, color) in palette.into_iter().enumerate() {
        let Some((symbol, tail)) = rest.split_once(' ') else {
            break;
        };
        let ink = match symbol {
            "│" => color,
            "\u{eba4}" => success_color(),
            "\u{ea87}" => error_color(),
            "\u{ea6c}" | "\u{f4e3}" => warning_color(),
            "\u{eabc}" | "\u{ea76}" => dim_color(),
            "\u{f192}" | "\u{f111}" | "◇" => color,
            _ => break,
        };
        if symbol != "│" {
            lane = Some(i);
            status = ink;
        }
        spans.push(Span::styled(
            format!("{} ", task_label(symbol)),
            Style::default().fg(ink),
        ));
        rest = tail;
    }
    let lane = lane?;
    let tint = if spans.len() > 2 {
        palette[lane]
    } else {
        status
    };
    if let Some((num, title)) = rest.split_once(' ')
        && num.len() == 2
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        spans.push(Span::styled(format!("{num} "), Style::default().fg(tint)));
        rest = title;
    }
    let alert = body.contains(['\u{ea87}', '\u{ea6c}']);
    spans.push(Span::styled(
        rest.to_owned(),
        Style::default().fg(if alert { status } else { Color::Reset }),
    ));
    let mut line = work_columns(
        Line::from(spans),
        right,
        if right.contains(':') {
            dim_color()
        } else {
            tint
        },
        width,
    );
    if active {
        line.style = Style::default().add_modifier(ratatui::style::Modifier::BOLD);
    }
    Some(line)
}

fn delivery_rows(content: &str, width: usize) -> Layout {
    let mut lines = Vec::new();
    let mut anchor = 0;
    let success = success_color();
    let divider = || Line::styled("─".repeat(width), Style::default().fg(dim_color()));
    lines.push(divider());
    for row in content.lines() {
        let (left, right) = row.split_once('\t').unwrap_or((row, ""));
        let (mark, text) = left
            .split_once(' ')
            .filter(|(mark, _)| {
                matches!(*mark, "›" | "·" | "✓" | "●" | "↗" | "+" | "×" | "─" | "│")
            })
            .unwrap_or(("", left));
        if matches!(mark, "›" | "·") && !right.is_empty() {
            let Some((icon, title)) = text.split_once(' ') else {
                continue;
            };
            let active = mark == "›";
            if active {
                anchor = lines.len();
            }
            let ink = if icon == "\u{eba4}" {
                success
            } else {
                accent_color()
            };
            let style = if active {
                Style::default().add_modifier(ratatui::style::Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(work_columns(
                Line::from(vec![
                    Span::styled(
                        format!("{mark} {} ", task_label(icon)),
                        Style::default().fg(ink),
                    ),
                    Span::styled(title.to_owned(), style),
                ]),
                right,
                dim_color(),
                width,
            ));
            continue;
        }
        if mark == "↗" || left.starts_with("× ‹") {
            lines.push(Line::default());
        }
        if mark == "─" {
            lines.push(divider());
        }
        let (prefix, ink) = match mark {
            "✓" => ("✓ ", success),
            "●" | "↗" => ("", Color::Reset),
            "+" => ("", success),
            "×" => ("", dim_color()),
            "─" => ("    ", Color::Reset),
            "│" => ("│   ", dim_color()),
            _ if left.starts_with("    ") => ("    ", dim_color()),
            _ => ("", Color::Reset),
        };
        let label = if mark.is_empty() {
            left.trim()
        } else {
            text.trim()
        };
        let reserve = if right.is_empty() {
            0
        } else {
            Line::from(right).width() + 1
        };
        for (i, mut part) in markdown::wrap_line(
            Line::styled(label.to_owned(), Style::default().fg(ink)),
            width
                .saturating_sub(prefix.chars().count() + reserve)
                .max(1),
        )
        .into_iter()
        .enumerate()
        {
            part.spans
                .insert(0, Span::styled(prefix, Style::default().fg(ink)));
            if matches!(mark, "✓" | "●") {
                part.style = part.style.add_modifier(ratatui::style::Modifier::BOLD);
            }
            lines.push(columns(
                part,
                if i == 0 { right } else { "" },
                accent_color(),
                width,
            ));
        }
        if mark == "─" {
            lines.push(Line::default());
        }
    }
    (lines, anchor)
}
#[cfg(test)]
fn rows(content: &str, width: usize) -> Layout {
    rows_with_owners(content, width, &mut Vec::new(), None, 0)
}
fn rows_with_owners(
    content: &str,
    width: usize,
    owners: &mut Vec<Option<usize>>,
    plan: Option<&TimelineTasks>,
    skip: usize,
) -> Layout {
    if content.contains("─ 关键进展\tV 原始记录") {
        return delivery_rows(content, width);
    }
    let mut result = Vec::new();
    let mut anchor = None;
    let focus_tasks = content.contains("Space 筛选");
    let mut highlighted = false;
    let mut summary = false;
    let mut lead = false;
    let delivery = content.contains("时间线 · 已交付");
    let mut owner = None;
    let mut history = false;
    let mut work = false;
    for (index, row) in content
        .lines()
        .enumerate()
        .filter(|(_, row)| !row.is_empty())
    {
        // Close the previous source row after all wrapping and truncation.
        owners.resize(result.len(), owner);
        if !row.starts_with(['▹', '▿', '▪', '↵']) {
            owner = None;
            work = false;
        }
        if matches!(
            row,
            "─ NOW" | "┊ NEXT" | "◆ Agents" | "◆ Completed" | "◆ Recent activity"
        ) && !result.is_empty()
        {
            result.push(Line::default());
        }
        if let Some(tasks) = plan {
            if index + skip == tasks.first_line {
                let shortcut = if width < 30 && !tasks.picker {
                    "P 全部任务"
                } else {
                    tasks.shortcut()
                };
                result.push(columns(
                    Line::styled(
                        tasks.heading(),
                        Style::default()
                            .fg(if tasks.attention {
                                warning_color()
                            } else {
                                dim_color()
                            })
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    ),
                    shortcut,
                    dim_color(),
                    width,
                ));
                continue;
            }
            let first = tasks.first_line + 1 + usize::from(tasks.picker);
            if let Some(task) = (index + skip)
                .checked_sub(first)
                .and_then(|i| tasks.rows.get(i))
            {
                highlighted = task.selected;
                if highlighted {
                    anchor = Some(result.len());
                }
                let mut item = columns(
                    Line::from(task.label.clone()),
                    &task.status,
                    dim_color(),
                    width.saturating_sub(2),
                );
                item.spans.insert(
                    0,
                    Span::styled(
                        if highlighted { "› " } else { "  " },
                        rail_style(highlighted),
                    ),
                );
                if task.selected || task.emphasized {
                    item.style = item.style.add_modifier(ratatui::style::Modifier::BOLD);
                }
                result.push(fit(&item, width));
                continue;
            }
        }
        if let Some(date) = row.strip_prefix("─ ")
            && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
        {
            let heading = if history {
                date.to_owned()
            } else {
                format!("较早的工作 · {date}")
            };
            history = true;
            result.push(fit(
                &Line::styled(heading, Style::default().fg(dim_color())),
                width,
            ));
            continue;
        }
        if row.starts_with("R 摘要 ") {
            continue;
        }
        if let Some(label) = row.strip_prefix("◇ ") {
            let (left, right) = label.split_once('\t').unwrap_or((label, ""));
            result.push(columns(
                Line::styled(left.to_owned(), Style::default().fg(success_color())),
                right,
                if right == "已部署" {
                    success_color()
                } else {
                    warning_color()
                },
                width,
            ));
            continue;
        }
        if row.starts_with("◆ 离开期间") {
            anchor = Some(result.len());
        }
        if let Some(level) = row.strip_prefix("时间线\t") {
            let mut tabs = Line::from(if width >= 36 {
                "时间线        V  "
            } else {
                "时间线  "
            });
            for name in ["概览", "标准", "详细"] {
                let style = if name == level {
                    Style::default()
                        .fg(accent_color())
                        .add_modifier(ratatui::style::Modifier::UNDERLINED)
                } else {
                    Style::default().fg(dim_color())
                };
                tabs.spans.push(Span::styled(format!(" {name} "), style));
            }
            result.push(fit(&tabs, width));
            continue;
        }
        if let Some(text) = row.strip_prefix("▿ ") {
            let style = Style::default().fg(dim_color());
            for part in markdown::wrap_line(
                Line::styled(text.to_owned(), style),
                width.saturating_sub(9).max(1),
            ) {
                let mut item = Line::from(Span::styled("│        ", rail_style(highlighted)));
                item.spans.extend(part.spans);
                result.push(fit(&item, width));
            }
            continue;
        }
        if row.starts_with(['▶', '▷', '▸', '·', '▹', '▪', '↵'])
            && (focus_tasks
                || content.contains("时间线\t")
                || content.contains("◆ 工作来源")
                || content.starts_with("◆ 时段报告"))
        {
            let (left, right) = row.split_once('\t').unwrap_or((row, ""));
            if summary && let Some(text) = row.strip_prefix("▹ ") {
                let style = if text.starts_with(['◆', '◉']) {
                    Style::default().fg(accent_color())
                } else if lead {
                    lead = false;
                    Style::default().add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    Style::default().fg(dim_color())
                };
                use unicode_segmentation::UnicodeSegmentation;
                use unicode_width::UnicodeWidthStr;
                let available = width.saturating_sub(4).max(1);
                let mut rest = text;
                while !rest.is_empty() {
                    let mut used = 0;
                    let mut end = rest.len();
                    let mut previous = 0;
                    for (i, g) in rest.grapheme_indices(true) {
                        used += g.width();
                        if used > available && i > 0 {
                            end = if previous > 0
                                && matches!(g, "。" | "，" | "；" | "！" | "？" | "、")
                            {
                                previous
                            } else {
                                i
                            };
                            break;
                        }
                        previous = i;
                    }
                    let mut line = Line::from(Span::styled(rest[..end].to_owned(), style));
                    rest = &rest[end..];

                    line.spans
                        .insert(0, Span::styled("│   ", Style::default().fg(info_color())));
                    result.push(fit(&line, width));
                }
                continue;
            }
            let mut item = if matches!(left, "▶" | "▷") {
                highlighted = left == "▶";
                let mut fields = right.splitn(5, '\t');
                let time = fields.next().unwrap_or_default();
                summary = time == "摘要";
                lead = summary;
                let title = fields.next().unwrap_or_default();
                let label = fields.next().unwrap_or_default();
                work = !summary;
                if work {
                    owner = fields.next().and_then(|index| index.parse().ok());
                    if let (Some(index), Some(status)) = (owner, fields.next()) {
                        if index > 0 && !history {
                            history = true;
                            result.push(fit(
                                &Line::styled("较早的工作", Style::default().fg(dim_color())),
                                width,
                            ));
                            owners.resize(result.len(), None);
                        }
                        if highlighted {
                            anchor = Some(result.len());
                        }
                        let (mark, state, color) = match status {
                            "completed" => ("✓", "已完成", success_color()),
                            "failed" => ("×", "失败", error_color()),
                            "rolled_back" => ("↶", "已回滚", warning_color()),
                            "blocked" => ("!", "受阻", warning_color()),
                            "needs_review" | "needs_user" => ("!", "待确认", warning_color()),
                            "waiting" => ("○", "等待中", warning_color()),
                            "cancelled" => ("–", "已取消", dim_color()),
                            "in_progress" => ("●", "进行中", accent_color()),
                            _ => ("○", "", dim_color()),
                        };
                        let edge = Span::styled(
                            if highlighted { "›" } else { " " },
                            rail_style(highlighted),
                        );
                        let mut spans = vec![
                            edge,
                            Span::styled(format!("{mark} "), Style::default().fg(color)),
                            Span::styled(format!("{time}  "), rail_style(highlighted)),
                        ];
                        if index == 0 {
                            spans.push(Span::styled(state, Style::default().fg(color)));
                            result.push(fit(&Line::from(spans), width));
                            spans = vec![Span::raw("   ")];
                        }
                        spans.push(Span::styled(
                            title.to_owned(),
                            if highlighted {
                                rail_style(true)
                            } else if index == 0 {
                                Style::default().add_modifier(ratatui::style::Modifier::BOLD)
                            } else {
                                Style::default()
                            },
                        ));
                        // Keep enough room for a conclusion even with multiple task labels.
                        let compact_label;
                        let label = if index > 0 && width < 36 {
                            compact_label =
                                fit(&Line::from(label.to_owned()), width.saturating_sub(21))
                                    .to_string();
                            compact_label.as_str()
                        } else {
                            label
                        };
                        result.push(work_columns(
                            Line::from(spans),
                            label,
                            if label.starts_with(|c: char| c.is_ascii_digit()) {
                                accent_color()
                            } else {
                                tool_color()
                            },
                            width,
                        ));
                        continue;
                    }
                }
                if highlighted {
                    anchor = Some(result.len());
                }
                let stamp = if time.is_empty() {
                    "     "
                } else if summary {
                    "摘要 "
                } else {
                    time
                };
                work_columns(
                    Line::from(vec![
                        Span::styled(
                            format!("{stamp}  "),
                            if summary {
                                Style::default().fg(info_color())
                            } else {
                                rail_style(highlighted)
                            },
                        ),
                        Span::styled(
                            title.to_owned(),
                            if work && highlighted {
                                rail_style(true)
                            } else if summary {
                                Style::default().add_modifier(ratatui::style::Modifier::BOLD)
                            } else {
                                Style::default()
                            },
                        ),
                    ]),
                    label,
                    if label.starts_with(|c: char| c.is_ascii_digit()) {
                        accent_color()
                    } else {
                        tool_color()
                    },
                    width.saturating_sub(2),
                )
            } else if left.starts_with(['▸', '·']) {
                highlighted = left.starts_with('▸');
                if highlighted {
                    anchor = Some(result.len());
                }
                columns(
                    Line::from(left.trim_start_matches(['▸', '·']).trim().to_owned()),
                    right,
                    dim_color(),
                    width.saturating_sub(2),
                )
            } else {
                let text = left
                    .strip_prefix("▹ ")
                    .or_else(|| left.strip_prefix("↵ ").filter(|_| summary))
                    .unwrap_or(left);
                let indent = "       ";
                let ink = if left.starts_with(['↵', '▪']) {
                    accent_color()
                } else {
                    dim_color()
                };
                columns(
                    Line::from(Span::styled(
                        format!("{indent}{text}"),
                        Style::default().fg(ink),
                    )),
                    right,
                    ink,
                    width.saturating_sub(2),
                )
            };
            if work {
                let symbol = if matches!(left, "▶" | "▷") {
                    if highlighted { "› " } else { "  " }
                } else {
                    "│ "
                };
                item.spans
                    .insert(0, Span::styled(symbol, rail_style(highlighted)));
                result.push(fit(&item, width));
                continue;
            }
            let edge = if highlighted && left.starts_with(['▶', '▸']) {
                "› "
            } else if highlighted || summary {
                "│ "
            } else {
                "  "
            };
            item.spans
                .insert(0, Span::styled(edge, rail_style(highlighted)));
            if highlighted {
                item.style = item.style.add_modifier(ratatui::style::Modifier::BOLD);
            }
            result.push(fit(&item, width));
            continue;
        }
        if row.starts_with("Space 筛选") {
            continue;
        }
        let selected = row.starts_with("◉ › Todo")
            || row.starts_with("╭─›")
            || row.starts_with("╰─›")
            || row.starts_with("  ›")
            || row.starts_with("│ ›");
        let active = selected || (!focus_tasks && row.starts_with("╭─"));
        if selected || row.starts_with("◉ ") && row.contains(" – ") {
            anchor = Some(result.len());
        } else if anchor.is_none() && (row == "─ NOW" || row.contains("时间线 ·")) {
            anchor = Some(result.len());
        }
        let (left, right) = row.split_once('\t').unwrap_or((row, ""));
        if let Some(line) = node_row(left, right, active, width) {
            result.push(line);
            continue;
        }
        if left.starts_with("┊         ") {
            result.push(fit(
                &Line::from(Span::styled(
                    left.to_owned(),
                    Style::default().fg(dim_color()),
                )),
                width,
            ));
            continue;
        }
        let (mark, label) = left
            .split_once(' ')
            .filter(|(m, _)| matches!(*m, "◉" | "─" | "!" | "●" | "◆" | "×" | "┊" | "│" | "◇"))
            .unwrap_or(("", left));
        let color = match mark {
            "◉" | "─" => accent_color(),
            "!" => warning_color(),
            "●" => success_color(),
            "◆" => tool_color(),
            _ => dim_color(),
        };
        let text = match mark {
            "×" => dim_color(),
            "◆" | "┊" => tool_color(),
            "◉" | "!" | "─" => color,
            _ => Color::Reset,
        };
        let mark = if mark == "×"
            && (label.starts_with("阶段 ")
                || label.starts_with("› 阶段 ")
                || label.starts_with("⌄ 阶段 ")
                || label.starts_with("━━")
                || label.starts_with("──")
                || label.starts_with("╺━"))
        {
            " "
        } else {
            mark
        };
        let prefix = if mark.is_empty() {
            String::new()
        } else {
            format!("{mark} ")
        };
        let right_width = Line::from(right).width();
        let reserve = if right.is_empty() || right_width + 12 > width {
            0
        } else {
            right_width + 1
        };
        let mut wrapped = markdown::wrap_line(
            Line::from(Span::styled(
                label.to_owned(),
                if matches!(mark, "─" | "◉" | "◆" | "┊") {
                    Style::default()
                        .fg(text)
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    Style::default().fg(text)
                },
            )),
            width
                .saturating_sub(prefix.chars().count() + reserve)
                .max(1),
        );
        for (n, line) in wrapped.iter_mut().enumerate() {
            if !prefix.is_empty() {
                let symbol = if n == 0 { prefix.as_str() } else { "│ " };
                line.spans.insert(
                    0,
                    Span::styled(symbol.to_owned(), Style::default().fg(color)),
                );
            }
            if active || mark == "◉" || row.contains("时间线 · 已交付") || delivery && mark == "●"
            {
                let delivered =
                    row.contains("时间线 · 已交付") || (active || mark == "●") && delivery;
                line.style = Style::default().add_modifier(ratatui::style::Modifier::BOLD);
                for span in &mut line.spans {
                    span.style = span.style.fg(if delivered {
                        success_color()
                    } else {
                        accent_color()
                    });
                }
            }
            if row.contains(" ! ") || row.contains("需要你") {
                for span in &mut line.spans {
                    span.style = span.style.fg(warning_color());
                }
            }
            if mark == "!" {
                line.style = line.style.add_modifier(ratatui::style::Modifier::BOLD);
            }
            if n == 0 && reserve > 0 {
                let pad = width.saturating_sub(line.width() + right_width);
                line.spans.push(Span::styled(
                    format!("{}{right}", " ".repeat(pad)),
                    Style::default().fg(if active { accent_color() } else { dim_color() }),
                ));
            }
        }
        if reserve == 0 && !right.is_empty() {
            wrapped.push(fit(
                &Line::from(Span::styled(
                    right.to_owned(),
                    Style::default().fg(dim_color()),
                )),
                width,
            ));
        }
        result.extend(wrapped);
    }
    owners.resize(result.len(), owner);
    let anchor = anchor.unwrap_or(result.len());
    (result, anchor)
}

pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    app: &dyn TuiState,
    content: &str,
    scroll: usize,
    focused: bool,
    header: crate::tui::TimelineHeader<'_>,
) {
    use crate::tui::TimelineView;
    let crate::tui::TimelineHeader {
        title,
        session,
        progress: percent,
        segments,
        view,
        expanded,
        follow,
        tasks: plan,
    } = header;
    // The host paints its dismiss button over the right edge after the rail.
    let title_width = super::super::side_panel_dismiss_area(area)
        .map_or(area.width, |close| close.x.saturating_sub(area.x))
        .saturating_sub(1) as usize;
    let duration = content
        .lines()
        .next()
        .and_then(|s| s.strip_prefix("◆ 已完成\t"))
        .filter(|_| view == TimelineView::Live);
    let task_count = plan.map(|p| format!("P {}/{}", p.done, p.total));
    let tasks = task_count.is_some();
    let title_line = columns(
        Line::from(if tasks {
            format!(" {session}  /  目标")
        } else {
            format!(" {session}")
        }),
        match view {
            TimelineView::Live if tasks => task_count.as_deref().unwrap_or_default(),
            TimelineView::Live
                if content.contains("时间线\t")
                    || content.contains("◆ 工作来源")
                    || content.contains("◆ 引用到主输入栏") =>
            {
                "目标  G"
            }
            TimelineView::Live if content.starts_with("◆ 时段报告") => "回顾",
            TimelineView::Live if duration.is_some() => duration.unwrap_or_default(),
            TimelineView::Live if title_width >= 36 => "Timeline  R 周期",
            TimelineView::Live if title_width >= 30 => "Timeline R 周期",
            TimelineView::Live => "R 周期",
            TimelineView::Discussion => "‹ 节点讨论",
        },
        accent_color(),
        title_width,
    );
    let Some(mut body) = super::super::draw_right_rail_chrome(
        frame,
        area,
        title_line,
        side_panel_border_style(focused),
    ) else {
        return;
    };
    if body.width < 4 || body.height == 0 {
        return;
    }
    super::super::clear_area(frame, body);
    let full_len = content.len();
    let mut content = content;
    let w = body.width as usize;
    if body.height >= 5 {
        let mut head = Vec::new();
        if view == TimelineView::Live {
            let state = content
                .lines()
                .next()
                .and_then(|r| r.strip_prefix("◆ "))
                .filter(|s| {
                    matches!(
                        *s,
                        "进行中"
                            | "已完成"
                            | "待确认"
                            | "受阻"
                            | "已取消"
                            | "目标已完成 · 仍有关联任务"
                    )
                });
            if state.is_some() || duration.is_some() {
                content = content.split_once('\n').map_or("", |(_, tail)| tail);
            }
            let ink = match state {
                Some("已完成") => success_color(),
                Some("受阻" | "待确认") => warning_color(),
                _ => accent_color(),
            };
            head.push(columns(
                Line::from(Span::styled(
                    title.to_owned(),
                    Style::default().add_modifier(ratatui::style::Modifier::BOLD),
                )),
                if content.contains("! 回看 · ") {
                    "回放中"
                } else {
                    state.unwrap_or_default()
                },
                ink,
                w,
            ));
        }
        if let Some(p) = percent
            && !content.contains("◆ 按任务筛选")
            && !content.contains("时间线\t")
            && !content.starts_with("◆ 时段报告")
            && !content.contains("◆ 工作来源")
            && !content.contains("◆ 引用到主输入栏")
            && duration.is_none()
            && view == TimelineView::Live
            && !content.starts_with("◆ 其他目标任务")
            && !content.lines().any(|row| {
                row.strip_prefix(['×', '●'])
                    .and_then(|s| s.strip_prefix(' '))
                    .is_some_and(|s| {
                        s.starts_with("━━") || s.starts_with("──") || s.starts_with("╺━")
                    })
            })
        {
            let suffix = format!(" {p}%");
            let cells = w.saturating_sub(suffix.len());
            let mut end = 0;
            let mut fraction = 0.;
            let mut spans = Vec::new();
            for (share, (ch, color)) in segments.into_iter().zip([
                ("━", success_color()),
                ("━", accent_color()),
                ("━", warning_color()),
                ("─", dim_color()),
            ]) {
                fraction += share;
                let next = (fraction * cells as f64).round() as usize;
                spans.push(Span::styled(
                    ch.repeat(next.saturating_sub(end)),
                    Style::default().fg(color),
                ));
                end = next;
            }
            spans.push(Span::raw(suffix));
            head.push(fit(&Line::from(spans), w));
        }
        let h = head.len() as u16;
        frame.render_widget(
            Paragraph::new(head),
            Rect::new(body.x, body.y, body.width, h),
        );
        body.y += h;
        body.height -= h;
    }
    if body.height >= 5 {
        body.height -= 1;
        let footer;
        let hint = if content.contains("◆ 引用到主输入栏") {
            "Enter 追加   Esc 取消   F8 移除引用"
        } else if content.contains("◆ 工作来源") {
            "Esc 返回                  Q 引用"
        } else if content.contains("Esc 返回来源") {
            "Q 引用来源  Esc 返回来源"
        } else if content.contains("←→ 选择 S 打开") {
            "←→ 选择  S 打开  Esc 返回"
        } else if content.contains("摘要\t") && content.contains("↵ 收起") {
            "Q 引用  Esc 返回"
        } else if content.starts_with("◆ 时段报告") {
            "↑↓ 选择  Enter 展开  R 周期  Esc 返回"
        } else if let Some(period) = content.lines().find(|row| row.starts_with("R 摘要 ")) {
            let keys = if content.contains("Space 筛选") {
                "Enter 选择  Esc 返回"
            } else if content.contains("◆ Enter 定位") {
                "Enter 定位  Esc 关闭"
            } else if content.contains("! 回看 · ") {
                "Home 最新"
            } else if content.contains("↵ Esc 收起") {
                "Esc 收起  S 来源"
            } else if content.contains("Esc 清除") {
                "Esc 清除筛选"
            } else {
                "Enter 展开"
            };
            footer = if content.contains("Space 筛选") || content.contains("◆ 离开期间") {
                format!("{keys}     R 摘要")
            } else {
                format!("{keys}    {period}")
            };
            &footer
        } else if duration.is_some() {
            body.height -= 1;
            frame.render_widget(
                Paragraph::new(fit(&Line::from("↑↓ 选择  Enter 查看  V 原始记录"), w))
                    .style(Style::default().fg(dim_color())),
                Rect::new(body.x, body.bottom(), body.width, 1),
            );
            "Esc 返回  R 周期"
        } else if view == TimelineView::Discussion {
            if content.contains("输入模式") {
                "Enter 追问  Ctrl+R 引用  Esc 返回"
            } else {
                "↑↓ 浏览  Tab 输入  Ctrl+R 引用  Esc 返回"
            }
        } else if content.contains("/timeline model") {
            "Esc 返回"
        } else if view == TimelineView::Live && content.starts_with("◆ 其他目标任务") {
            "↑↓ 选择任务   Esc 返回"
        } else if view == TimelineView::Live
            && (content.contains("时间线 ·") || tasks || content.contains(" Todo"))
        {
            if content.contains("Space 筛选") {
                if tasks {
                    "↑↓ 选择 Enter 筛选 Tab/Esc 返回"
                } else {
                    "Tab 切区 ↑↓ 选择 Space 筛选 Enter 折叠/展开"
                }
            } else if content.contains("Esc 清除") {
                "↑↓ 选择  Esc 清除并返回原位  End 最新"
            } else if content.contains("回看中") {
                "↑↓ 选择  Enter 详情  End 回到当前"
            } else if !tasks && !content.contains(" Todo") {
                "↑↓ 选择  Enter 详情  End 最新  R 周期"
            } else {
                "Tab 切区 ↑↓ 选择 Enter 详情 D 讨论"
            }
        } else if !follow {
            "End · resume live"
        } else if focused {
            if expanded {
                "Enter · collapse"
            } else {
                "Enter · expand"
            }
        } else if expanded {
            "/timeline collapse"
        } else {
            "/timeline expand"
        };
        frame.render_widget(
            Paragraph::new(fit(&Line::from(hint.to_owned()), w))
                .style(Style::default().fg(dim_color())),
            Rect::new(
                body.x,
                body.bottom() + u16::from(duration.is_some()),
                body.width,
                1,
            ),
        );
    }
    draw_body(
        frame,
        body,
        app,
        content,
        scroll,
        follow,
        Some(view),
        plan,
        usize::from(content.len() != full_len),
    );
}

pub(super) fn draw_workers(
    frame: &mut Frame,
    area: Rect,
    app: &dyn TuiState,
    content: &str,
    scroll: usize,
    focused: bool,
) {
    let title = Line::from(Span::styled(
        " Agents ",
        Style::default()
            .fg(accent_color())
            .add_modifier(ratatui::style::Modifier::BOLD),
    ));
    if let Some(body) =
        super::super::draw_right_rail_chrome(frame, area, title, side_panel_border_style(focused))
    {
        super::super::clear_area(frame, body);
        draw_body(frame, body, app, content, scroll, false, None, None, 0);
    }
}
fn draw_body(
    frame: &mut Frame,
    body: Rect,
    app: &dyn TuiState,
    content: &str,
    scroll: usize,
    follow: bool,
    view: Option<crate::tui::TimelineView>,
    plan: Option<&TimelineTasks>,
    skip: usize,
) {
    use crate::tui::TimelineView;
    if view != Some(TimelineView::Live) && !super::super::secondary_render_active() {
        set_timeline_hover(None);
    }
    let layout = panel_layout(content, body.width as usize, plan, skip);
    let (lines, anchor) = &layout.rows;
    let h = body.height as usize;
    let max = lines.len().saturating_sub(h);
    let start = if follow {
        match view {
            Some(TimelineView::Live) if *anchor < h.saturating_sub(4) => 0,
            Some(TimelineView::Live) => anchor.saturating_sub(h.saturating_sub(3).min(h / 3)),
            Some(TimelineView::Discussion) => max,
            None => 0,
        }
    } else {
        scroll
    }
    .min(max);
    let end = (start + h).min(lines.len());
    super::super::set_pinned_pane_total_lines(lines.len());
    super::super::set_last_diff_pane_max_scroll(max);
    super::super::set_last_diff_pane_effective_scroll(start);
    record_side_pane_snapshot(lines, start, end, body);
    let mut visible = lines[start..end].to_vec();
    let mut sticky = false;
    if view == Some(TimelineView::Live)
        && follow
        && h >= 8
        && start > 0
        && *anchor > start
        && let Some(todo) = lines[..start].iter().find(|line| {
            line.spans.iter().any(|s| {
                s.content.contains(" Todo")
                    || s.content.starts_with("◆ 任务摘要")
                    || s.content.starts_with("◆ 需要确认")
            })
        })
    {
        visible[0] = todo.clone();
        sticky = true;
    }
    if view == Some(TimelineView::Live) {
        let mut owners = layout.owners[start..end].to_vec();
        if sticky {
            owners[0] = None;
        }
        publish_work_rows(body, &mut visible, owners);
    }
    apply_side_selection_highlight(app, &mut visible, start);
    frame.render_widget(Paragraph::new(visible), body);
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn task_states_keep_text_and_time_at_42_columns() {
        for (icon, label, color) in [
            ("\u{eba4}", "完成", success_color()),
            ("\u{ea87}", "失败", error_color()),
            ("\u{f4e3}", "等待", warning_color()),
        ] {
            let (lines, anchor) = rows(
                &format!("◆ Todo\n  › {icon} 01 检查部署记录\t16:22\nSpace 筛选"),
                42,
            );
            let line = &lines[anchor];
            assert!(
                line.spans
                    .iter()
                    .any(|s| s.content.trim() == label && s.style.fg == Some(color))
            );
            assert!(line.to_string().ends_with("16:22"));
            assert_eq!(line.width(), 42);
            assert!(line.style.bg.is_none());
        }
    }

    #[test]
    fn non_work_selection_has_a_marker_without_background_or_hits() {
        for content in [
            "时间线\t标准\n▶\t摘要\t10:00 – 10:15\t↵ 展开\n▹ 继续检查",
            "◆ 工作来源\n· 记录一\t10:00\n▸ 记录二\t10:15",
            "◆ 按任务筛选\n▸ 验证\t1/2\n· 部署\t0/1\nSpace 筛选",
        ] {
            let view = layout(content, 42);
            let (lines, anchor) = &view.rows;
            assert!(lines[*anchor].to_string().starts_with('›'));
            assert!(view.owners.iter().all(Option::is_none));
            assert!(lines.iter().all(|line| line.width() <= 42
                && line.style.bg.is_none()
                && line.spans.iter().all(|s| s.style.bg.is_none())));
        }
    }

    #[test]
    fn timeline_delivery_scope_is_not_a_status_column() {
        let (rendered, _) = rows("◇ 演示 · 已部署", 42);
        assert!(rendered[0].to_string().contains("演示 · 已部署"));
    }

    #[test]
    fn collapsed_report_keeps_status_at_42_columns() {
        let title =
            "桌面和终端窄栏结论截断已修复并在回放中验证，本地提交未推送或部署，Luma-Q7S 待确认。";
        let (lines, anchor) = rows(
            &format!("时间线\t标准\n▶\t摘要\t10:00 – 10:15\t↵ 展开\n▹ {title}"),
            42,
        );
        let body = &lines[anchor + 1..];
        assert!(body.len() <= 3 && body.iter().all(|l| l.width() <= 42));
        let text = body
            .iter()
            .map(|l| l.spans[1].content.as_ref())
            .collect::<String>();
        assert_eq!(text, title);
    }
    #[test]
    fn timeline_report_at_42_columns() {
        let lead = "Herdr 和 TUI 的时间线已统一，测试通过，尚未确认安装。";
        let next = "本机更新和正式窗口检查仍在进行。";
        let content = format!(
            "时间线\t标准\n▶\t摘要\t10:00 – 10:15\t↵ 收起\n▹ {lead}\n▹ ◆ 下一步\n▹ {next}\n↵ S 来源\tQ 引用"
        );
        let (lines, anchor) = rows(&content, 42);
        assert!(lines.iter().all(|l| l.width() <= 42));
        assert!(lines[anchor + 1].spans.iter().any(|s| {
            s.style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        }));
        let text = lines
            .iter()
            .map(|l| l.to_string().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n");
        let plain = text.replace("\n│   ", "");
        assert!(plain.contains(lead) && plain.contains(next), "{text}");
    }
    #[test]
    fn live_hits_follow_wrapped_rows_and_viewport() {
        let content = "时间线\t概览\n▶\t09:12\t选中\t\t12\n▿ 这一行展开后的内容应当跨越多个物理行并保留所属节点\n↵ Esc 收起\tQ 引用\n▷\t08:00\t其他\t\t13\n▹ 说明\nR 摘要  Q 引用";
        let layout = layout(content, 22);
        let (lines, anchor) = &layout.rows;
        assert_eq!(*anchor, 1);
        assert_eq!(layout.owners[0], None);
        let next = lines.len() - 2;
        assert!(next > 4);
        assert!(lines[*anchor].to_string().starts_with('›'));
        assert!(lines[next].to_string().starts_with(' '));
        for i in *anchor + 1..next {
            assert!(lines[i].to_string().starts_with('│'));
            assert_eq!(lines[i].spans[0].style.fg, Some(accent_color()));
            assert_eq!(layout.owners[i], Some(12));
        }
        let mut visible = lines[next - 1..].to_vec();
        set_timeline_hover(None);
        publish_work_rows(
            Rect::new(10, 5, 22, 4),
            &mut visible,
            layout.owners[next - 1..].to_vec(),
        );
        assert!(set_timeline_hover(Some((31, 6))));
        assert!(!set_timeline_hover(Some((10, 7))));
        publish_work_rows(
            Rect::new(10, 5, 22, 4),
            &mut visible,
            layout.owners[next - 1..].to_vec(),
        );
        assert_eq!(timeline_node_at(9, 5), None);
        assert_eq!(timeline_node_at(10, 4), None);
        assert_eq!(timeline_node_at(10, 5), Some(12));
        assert_eq!(timeline_node_at(31, 6), Some(13));
        assert_eq!(timeline_node_at(10, 7), Some(13));
        assert_eq!(timeline_node_at(32, 7), None);
        assert_eq!(timeline_node_at(10, 8), None);
        assert_eq!(visible[0].spans[0].style.fg, Some(accent_color()));
        assert_eq!(visible[1].spans[0].style.fg, Some(header_icon_color()));
        assert_eq!(visible[2].spans[0].style.fg, Some(header_icon_color()));
        assert_eq!(lines[next].spans[0].style.fg, Some(dim_color()));
        clear_timeline_hits();
        assert_eq!(timeline_node_at(10, 5), None);
        clear_timeline_hits();
        assert_eq!(HOVER.with(|hover| hover.get()), None);
    }
    #[test]
    fn history_focus_does_not_change_status_or_date_ownership() {
        for width in [26, 42, 80] {
            for edge in ["▶", "▷"] {
                let content = format!(
                    "时间线\t标准\n─ 2025-12-31\n{edge}\t23:58\t{}已回滚\t01 02\t1\trolled_back\n▹ 说明保留",
                    "服务部署".repeat(12)
                );
                let view = layout(&content, width);
                let lines = &view.rows.0;
                assert!(lines.iter().all(|line| line.width() <= width));
                assert!(lines[1].to_string().contains("2025-12-31"));
                assert_eq!(view.owners[1], None);
                assert_eq!(view.owners[2], Some(1));
                assert_eq!(lines[2].to_string().starts_with('›'), edge == "▶");
                assert_eq!(lines[2].spans[1].style.fg, Some(warning_color()));
                assert!(lines[2].to_string().contains("已回滚"));
                assert!(lines[3].to_string().contains("说明保留"));
            }
        }
    }
    #[test]
    fn live_compact_history_at_multiple_widths() {
        let content = "时间线\t概览\n▷\t09:11\t共享服务仍在运行旧版\t\t0\tin_progress\n▿ 四个入口已更新，连接旧服务的会话仍在使用旧版会话树。\n▶\t09:08\t终端复验超长中文标题需要保留最后的结论未通过\t01\t1\tfailed\n▷\t09:08\t完成安装\t\t2\tcompleted";
        for width in [26, 42, 80] {
            let view = layout(content, width);
            let (lines, anchor) = &view.rows;
            assert!(lines.iter().all(|l| l.width() <= width));
            assert!(lines[1].to_string().contains("● 09:11  进行中"));
            assert!(lines[2].to_string().contains("共享服务"));
            let i = *anchor;
            assert!(view.owners[1..i - 1].iter().all(|o| *o == Some(0)));
            assert_eq!(view.owners[i - 1], None);
            assert_eq!(lines[i - 1].to_string(), "较早的工作");
            assert_eq!(&view.owners[i..], &[Some(1), Some(2)]);
            let selected = lines[i].to_string();
            assert!(
                selected.starts_with("›× 09:08")
                    && selected.contains("未通过")
                    && selected.ends_with("01"),
                "{selected}"
            );
            assert_eq!(lines[i].spans[0].style.fg, Some(accent_color()));
            assert!(lines[i + 1].to_string().starts_with(" ✓ 09:08"));
        }
    }
    #[test]
    fn live_selection_and_outcome_at_42_columns() {
        let content = "◆ Todo  2/2\tP 全部任务\n· 01 测试\t完成\n时间线\t标准\n▶\t04:30\t超长集成检查的中文名称与完整工作记录未通过\t19 21\n▹ 仍需复查\n↵ 展开\tQ 引用\n▷\t\t其他工作\t构建";
        let (lines, anchor) = rows(content, 42);
        assert!(lines.iter().all(|l| l.width() <= 42));
        let selected = lines[anchor].to_string();
        assert!(
            selected.contains("04:30")
                && selected.contains("未通过")
                && selected.ends_with("19 21"),
            "{selected}"
        );
        assert!(lines[anchor + 2].to_string().contains("Q 引用"));
        assert_eq!(lines[anchor].style.bg, lines[anchor + 2].style.bg);
        assert!(lines[anchor..].iter().all(|line| line.style.bg.is_none()));
    }
    #[test]
    fn todo_panel_keys_at_42_columns() {
        for (i, (content, plan)) in crate::tui::App::todo_panel_samples()
            .into_iter()
            .enumerate()
        {
            let (lines, anchor) = rows_with_owners(&content, 42, &mut Vec::new(), Some(&plan), 0);
            assert!(lines.iter().all(|l| l.width() <= 42));
            let text = lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(text.contains("需要确认"));
            assert!(text.contains(if (2..=4).contains(&i) {
                "Z 展开"
            } else {
                "Z 折叠"
            }));
            assert!(text.contains("03 任务c长标题"));
            assert_eq!(text.contains("04 任务d"), matches!(i, 1 | 3));
            assert_eq!(text.contains("02 任务b"), !matches!(i, 2 | 4));
            if matches!(i, 1 | 3) {
                assert!(lines[anchor].to_string().contains("03 任务c"));
            }
        }
    }
    #[test]
    fn compact_summary_at_42_columns() {
        use crate::tui::TimelineTaskRow;
        let task = |label: &str, selected, emphasized| TimelineTaskRow {
            label: label.into(),
            status: String::new(),
            selected,
            emphasized,
        };
        let mut plan = TimelineTasks {
            first_line: 1,
            done: 1,
            total: 2,
            attention: true,
            folded: false,
            picker: false,
            rows: vec![
                task("\u{eba4} 01 检查", false, false),
                task("\u{ea6c} 02 核对", true, false),
            ]
            .into(),
        };
        let exported = plan.to_string();
        assert_eq!(
            exported,
            "◆ 需要确认  1/2\tP 全部任务  Z 折叠\n· \u{eba4} 01 检查\n▸ \u{ea6c} 02 核对\n"
        );
        let content = exported.as_str();
        let layout = panel_layout(content, 42, Some(&plan), 1);
        let (lines, anchor) = layout.rows.clone();
        assert!(lines.iter().all(|l| l.width() <= 42));
        plan.attention = false;
        std::sync::Arc::make_mut(&mut plan.rows)[0] = task(
            "不同图标 01 这是很长的任务名称需要保证只占一行并且执行中时加粗",
            false,
            true,
        );
        let next = panel_layout(content, 42, Some(&plan), 1);
        let running = &next.rows.0;
        assert!(running[0].to_string().contains("任务摘要"));
        assert_eq!(running.len(), 3);
        assert!(
            running[1].width() <= 42
                && running[1]
                    .style
                    .add_modifier
                    .contains(ratatui::style::Modifier::BOLD)
        );
        let heading = lines[0].to_string();
        assert!(
            heading.contains("需要确认") && !heading.contains("1/2") && heading.contains("Z 折叠")
        );
        assert_eq!(anchor, 2);
        assert_eq!(lines[1].to_string().trim(), "\u{eba4} 01 检查");
        assert_eq!(lines[anchor].to_string().trim(), "› \u{ea6c} 02 核对");
        assert!(
            lines[anchor]
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }
    #[test]
    fn projected_plan_at_42_columns() {
        let (lines, anchor) = rows(
            "◆ 其他目标任务\tEsc 返回\n  › \u{eabc} 13 后续计划 · 较长的无节点任务名称\tpending",
            42,
        );
        assert_eq!(anchor, 1);
        assert!(lines.iter().all(|l| l.width() <= 42));
    }
    #[test]
    fn delivery_at_42_columns() {
        let (lines, anchor) = rows(
            "✓ 已交付\n● 已更新\n─ 关键进展\tV 原始记录\n· \u{f192} 按起止分组，压缩版本证据\t02:17\n│   继续核对\n› \u{eba4} 完成页已热更新\t02:21",
            42,
        );
        assert!(lines.iter().all(|l| l.width() <= 42));
        assert_eq!(lines[anchor].width(), 42);
        assert!(lines[anchor].to_string().ends_with("02:21"));
        assert!(lines[anchor - 2].to_string().ends_with("02:17"));
    }
    #[test]
    fn timeline_return_at_42_columns() {
        for (name, content) in ["overview", "review", "decision"]
            .into_iter()
            .zip(crate::tui::App::timeline_return_samples())
        {
            let (lines, _) = rows(&content, 42);
            assert!(lines.iter().all(|line| line.width() <= 42));
            let text = lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(text.contains("概览"));
            assert_eq!(text.contains("离开期间"), name == "review");
            assert_eq!(text.contains("为什么不再缩短"), name == "decision");
        }
    }
    #[test]
    fn projected_levels_at_42_columns() {
        use crate::timeline_feed::{Feed, Node, Objective, Task};
        let goal = |id: &str, name: &str| Objective {
            id: id.into(),
            title: id.into(),
            tasks: ["a", "b"]
                .map(|key| Task {
                    id: key.into(),
                    title: if id == "current" {
                        format!("{name}{key}的长任务标题在窄栏内仍需保留状态及原编号")
                    } else {
                        name.into()
                    },
                    status: if key == "b" { "in_progress" } else { "pending" }.into(),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let feed = Feed {
            current: "current".into(),
            objectives: vec![goal("old", "验证输入"), goal("current", "测试")],
            nodes: [
                (1, "task", "任务变更"),
                (2, "progress", "后台工作"),
                (3, "result", "交付结论很长很长也要给两个关联任务留出位置"),
            ]
            .map(|(seq, kind, title)| Node {
                id: format!("n{seq}"),
                seq,
                at: 120,
                objective_id: if seq == 2 { "old" } else { "current" }.into(),
                task_ids: if seq == 3 {
                    vec!["a".into(), "b".into()]
                } else {
                    vec!["a".into()]
                },
                kind: kind.into(),
                title: title.into(),
                ..Default::default()
            })
            .to_vec(),
            ..Default::default()
        };
        let [overview, standard, detail] = crate::tui::App::timeline_level_samples(feed);
        for (content, progress, task) in [
            (standard, true, false),
            (detail, true, true),
            (overview, false, false),
        ] {
            let (lines, _) = rows(&content, 42);
            assert!(lines.iter().all(|line| line.width() <= 42));
            let rendered: Vec<_> = lines.iter().map(ToString::to_string).collect();
            let plan: Vec<_> = rendered
                .iter()
                .filter(|s| s.contains("测试b") || s.contains("测试a"))
                .collect();
            assert_eq!(plan.len(), 2, "{rendered:?}");
            assert!(plan[0].contains("测试b") && plan[0].contains("02"));
            assert!(plan[1].contains("测试a") && plan[1].contains("01"));
            assert!(
                rendered
                    .iter()
                    .any(|s| s.contains("交付结论") && s.ends_with("01 02")),
                "{rendered:?}"
            );
            assert_eq!(
                rendered
                    .iter()
                    .any(|s| s.contains("后台工作") && s.ends_with("验证输入")),
                progress
            );
            assert_eq!(
                rendered
                    .iter()
                    .any(|s| s.contains("任务变更") && s.ends_with("01")),
                task
            );
        }
    }
    #[test]
    fn long_check_keeps_outcome_at_42_columns() {
        for outcome in ["失败", "复测通过", "未通过"] {
            let text =
                format!("  › ◇ 输入检查 very_long_integration_test_name {outcome}\t16:22 01/04");
            let (lines, _) = rows(&text, 42);
            let row = lines[0].to_string();
            assert!(
                row.contains("输入") && row.contains(outcome) && row.ends_with("16:22 01/04"),
                "{row}"
            );
            assert_eq!(lines[0].width(), 42);
        }
    }
    #[test]
    fn mixed_task_suffixes_at_42_columns() {
        for suffix in ["16:22 01/04", "验证输入"] {
            let text = format!("  › ◇ 很长的工作标题不应挤掉行尾任务关联和时间\t{suffix}");
            let (lines, _) = rows(&text, 42);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].width(), 42);
            assert!(lines[0].to_string().ends_with(suffix));
        }
    }
    #[test]
    fn parallel_tracks_keep_time_and_color_at_42_columns() {
        let text = "  › │ │ │ \u{f192} 04 很长的验证任务名称需要为右侧时间留出位置\t16:22\n  │ │ │ │ ◇ 04 回归\t16:23";
        let (lines, anchor) = rows(text, 42);
        assert_eq!(anchor, 0);
        assert_eq!(lines.len(), 2);
        for line in lines {
            assert_eq!(line.width(), 42);
            assert_eq!(line.spans.last().unwrap().content.len(), 5);
        }
    }
    #[test]
    fn report_without_sources_and_collapsed_todo_have_anchors() {
        for text in [
            "◆ 报告\n◉ 12-28 16:15 – 16:30",
            "◆ 任务\n◉ › Todo\t4/4\nSpace 筛选",
        ] {
            let (lines, anchor) = rows(text, 42);
            assert_eq!(anchor, 1);
            assert_eq!(lines.len(), 2);
        }
    }
    #[test]
    fn selected_task_is_anchor_and_time_stays_in_bounds() {
        let text = "◆ Todo\t2/4\n╭─› 验证缩放和吸附位置\t16:22\n│ 时间线 · 实时\nSpace 筛选";
        for width in [18, 42] {
            let (lines, anchor) = rows(text, width);
            assert_eq!(anchor, 1);
            assert!(
                lines[anchor]
                    .spans
                    .iter()
                    .any(|s| s.content.ends_with("16:22"))
            );
            assert!(lines.iter().all(|l| l.width() <= width));
        }
    }
}
