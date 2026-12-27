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
    for row in content.lines() {
        if row == "─ NOW" {
            anchor = Some(result.len());
        }
        let (mark, label) = row.split_once(' ').unwrap_or(("", row));
        let color = match mark {
            "◉" | "─" => accent_color(),
            "!" => rgb(242, 185, 97),
            "●" => rgb(103, 204, 155),
            "◆" => tool_color(),
            _ => dim_color(),
        };
        let text = match mark {
            "│" | "×" | "┊" | "◇" => dim_color(),
            "◉" | "!" | "─" => color,
            _ => Color::Reset,
        };
        let mut wrapped = markdown::wrap_line(
            Line::from(Span::styled(label.to_owned(), Style::default().fg(text))),
            width.saturating_sub(2).max(1),
        );
        for (n, line) in wrapped.iter_mut().enumerate() {
            let symbol = if n == 0 {
                mark
            } else if mark == "◇" {
                "┊"
            } else {
                "│"
            };
            line.spans.insert(
                0,
                Span::styled(format!("{symbol} "), Style::default().fg(color)),
            );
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
    header: (&str, Option<u8>, bool, bool),
) {
    let (title, percent, expanded, follow) = header;
    let title_line = Line::from(Span::styled(
        if follow {
            " Timeline · live "
        } else {
            " Timeline · history "
        },
        Style::default().fg(accent_color()),
    ));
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
        let mut head = vec![fit(&Line::from(title.to_owned()), w)];
        if let Some(p) = percent {
            let suffix = format!(" {p}%");
            let cells = w.saturating_sub(suffix.len()).min(22);
            let line =
                crate::tui::info_widget::render_progress_bar(p, cells, accent_color(), suffix);
            head.push(fit(&line, w));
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
        let hint = if !follow {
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
    let layout = layout(content, w);
    let (lines, anchor) = layout.as_ref();
    let h = body.height as usize;
    let max = lines.len().saturating_sub(h);
    let start = if follow {
        anchor.saturating_sub(h.saturating_sub(2).min(h * 3 / 5))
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
