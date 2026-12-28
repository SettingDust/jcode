use super::*;
use jcode_tui_render::truncate_line_with_ellipsis_to_width as fit;

// A live agent repaints frequently even when the sidebar is unchanged.
// Keep a single layout per render thread and invalidate on resize or content change.
type Layout = (Vec<Line<'static>>, usize);
thread_local! {
    static LAST_LAYOUT: std::cell::RefCell<Option<(usize,String,std::rc::Rc<Layout>)>> = const { std::cell::RefCell::new(None) };
}
fn layout(content: &str, width: usize) -> std::rc::Rc<Layout> {
    LAST_LAYOUT.with(|cache| {
        if let Some((w, text, previous)) = cache.borrow().as_ref()
            && *w == width
            && text == content
        {
            return previous.clone();
        }
        let next = std::rc::Rc::new(rows(content, width));
        if content.len() <= 128 * 1024 {
            cache.replace(Some((width, content.to_owned(), next.clone())));
        }
        next
    })
}

fn rows(content: &str, width: usize) -> (Vec<Line<'static>>, usize) {
    let mut result = Vec::new();
    let mut anchor = None;
    let focus_tasks = content.contains("Space 筛选");
    let delivery = content.contains("时间线 · 已交付");
    for row in content.lines().filter(|row| !row.is_empty()) {
        if matches!(
            row,
            "─ NOW" | "┊ NEXT" | "◆ Agents" | "◆ Completed" | "◆ Recent activity"
        ) && !result.is_empty()
        {
            result.push(Line::default());
        }
        let selected = row.starts_with("╭─›")
            || row.starts_with("╰─›")
            || row.starts_with("  ›")
            || row.starts_with("│ ›");
        let active = selected || (!focus_tasks && row.starts_with("╭─"));
        if selected || row.starts_with("◉ ") && row.contains(" 来源") {
            anchor = Some(result.len());
        } else if anchor.is_none() && (row == "─ NOW" || row.contains("时间线 ·")) {
            anchor = Some(result.len());
        }
        let (left, right) = row.split_once('\t').unwrap_or((row, ""));
        let (mark, label) = left
            .split_once(' ')
            .filter(|(m, _)| matches!(*m, "◉" | "─" | "!" | "●" | "◆" | "×" | "┊" | "│" | "◇"))
            .unwrap_or(("", left));
        let color = match mark {
            "◉" | "─" => accent_color(),
            "!" => rgb(242, 185, 97),
            "●" => rgb(103, 204, 155),
            "◆" => tool_color(),
            _ => dim_color(),
        };
        let text = match mark {
            "×" => dim_color(),
            "◆" | "┊" => tool_color(),
            "◉" | "!" | "─" => color,
            _ => Color::Reset,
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
                line.style = Style::default()
                    .bg(if delivered {
                        rgb(24, 51, 46)
                    } else {
                        rgb(36, 50, 71)
                    })
                    .add_modifier(ratatui::style::Modifier::BOLD);
                for span in &mut line.spans {
                    span.style = span.style.fg(if delivered {
                        rgb(103, 220, 185)
                    } else {
                        accent_color()
                    });
                }
            }
            if row.contains(" ! ") || row.contains("需要你") {
                for span in &mut line.spans {
                    span.style = span.style.fg(rgb(242, 185, 97));
                }
            }
            // Keep parallel lanes in the same color on task and event rows.
            if n == 0
                && (left.starts_with("  ")
                    || left.starts_with("╭─")
                    || left.starts_with("╰─")
                    || left.starts_with("│ "))
                && let Some(first) = line.spans.first()
                && let Some((offset, _)) = first.content.char_indices().nth(4)
            {
                let (prefix, rest) = first.content.split_at(offset);
                let count = rest.len() - rest.trim_start_matches("│ ").len();
                if count > 0 {
                    let mut spans = vec![Span::styled(prefix.to_owned(), first.style)];
                    for color in [accent_color(), rgb(197, 161, 255), rgb(103, 220, 185)]
                        .into_iter()
                        .take(count / "│ ".len())
                    {
                        spans.push(Span::styled("│ ", Style::default().fg(color)));
                    }
                    spans.push(Span::styled(rest[count..].to_owned(), first.style));
                    line.spans.splice(..1, spans);
                }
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
    } = header;
    let title_line = Line::from(vec![
        Span::styled(
            " Timeline ",
            Style::default()
                .fg(accent_color())
                .add_modifier(ratatui::style::Modifier::BOLD),
        ),
        Span::raw(format!("· {session} ")),
    ]);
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
    let w = body.width as usize;
    if body.height >= 5 {
        let tabs = [
            (TimelineView::Live, "1 实时"),
            (TimelineView::Reports, "2 报告"),
        ];
        let mut head = vec![fit(
            &Line::from(
                tabs.into_iter()
                    .map(|(tab, label)| {
                        Span::styled(
                            format!("{label} "),
                            if view == tab {
                                Style::default().fg(accent_color()).add_modifier(
                                    ratatui::style::Modifier::BOLD
                                        | ratatui::style::Modifier::UNDERLINED,
                                )
                            } else {
                                Style::default().fg(dim_color())
                            },
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            w,
        )];
        if view == TimelineView::Discussion {
            head[0] = Line::from("讨论 · 1 实时  2 报告");
        }
        if view == TimelineView::Live {
            head.push(fit(&Line::from(title.to_owned()), w));
        } else if view == TimelineView::Reports {
            head[0] = Line::from("‹ 定时报告                S 设置");
        } else {
            head[0] = Line::from("‹ 节点讨论");
        }
        if let Some(p) = percent
            && view == TimelineView::Live
        {
            let suffix = format!(" {p}%");
            let cells = w.saturating_sub(suffix.len());
            let mut end = 0;
            let mut fraction = 0.;
            let mut spans = Vec::new();
            for (share, (ch, color)) in segments.into_iter().zip([
                ("━", rgb(103, 204, 155)),
                ("━", accent_color()),
                ("━", rgb(242, 185, 97)),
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
        let hint = if view == TimelineView::Discussion {
            if content.contains("输入模式") {
                "Enter 追问  Ctrl+R 引用  Esc 返回"
            } else {
                "↑↓ 浏览  Tab 输入  Ctrl+R 引用  Esc 返回"
            }
        } else if view == TimelineView::Reports {
            if content.contains("Esc 返回报告") {
                "↑↓ 滚动 Esc 返回报告"
            } else if content.contains("切换原文") {
                "↑↓ 滚动 Enter 原文 Esc 返回"
            } else if content.contains("/timeline model") {
                "Esc 返回"
            } else {
                "←→ 区间 ↑↓ 选择 Enter 读 Tab 切区 Esc 退"
            }
        } else if view == TimelineView::Live && content.contains("时间线 ·") {
            if content.contains("Space 筛选") {
                "↑↓ 选择  Space 筛选  Enter 折叠/展开  Tab"
            } else if content.contains("Esc 清除") {
                "↑↓ 选择  Esc 清除并返回原位  End 最新"
            } else if content.contains("回看中") {
                "↑↓ 选择  Enter 详情  End 回到当前"
            } else if !content.contains(" Todo") {
                "↑↓ 选择  Enter 详情  End 最新  R 报告"
            } else {
                "↑↓ 选择 Tab 切区 Enter 详情 D 讨论 R 报告"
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
            Paragraph::new(fit(&Line::from(hint), w)).style(Style::default().fg(dim_color())),
            Rect::new(body.x, body.bottom(), body.width, 1),
        );
    }
    draw_body(frame, body, app, content, scroll, follow, Some(view));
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
        draw_body(frame, body, app, content, scroll, false, None);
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
) {
    use crate::tui::TimelineView;
    let layout = layout(content, body.width as usize);
    let (lines, anchor) = layout.as_ref();
    let h = body.height as usize;
    let max = lines.len().saturating_sub(h);
    let start = if follow {
        match view {
            Some(TimelineView::Live) if *anchor < h.saturating_sub(4) => 0,
            Some(TimelineView::Live) => anchor.saturating_sub(h.saturating_sub(3).min(h / 3)),
            Some(TimelineView::Reports) if *anchor < lines.len() => {
                anchor.saturating_sub(h.saturating_sub(2))
            }
            Some(TimelineView::Reports) => 0,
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
    apply_side_selection_highlight(app, &mut visible, start);
    frame.render_widget(Paragraph::new(visible), body);
}

#[cfg(test)]
mod layout_tests {
    use super::*;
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
