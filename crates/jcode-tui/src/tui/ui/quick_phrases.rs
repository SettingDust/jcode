use super::*;
use crate::config::QuickPhrase;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct QuickPhraseBar {
    start: Cell<usize>,
    targets: RefCell<Vec<(Rect, Action)>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Phrase(&'static str),
    Page(usize),
}

impl QuickPhraseBar {
    pub(super) fn clear(&self) {
        self.targets.borrow_mut().clear();
    }

    pub(crate) fn click(&self, x: u16, y: u16) -> Option<Action> {
        let targets = self.targets.borrow();
        let &(_, action) = targets
            .iter()
            .find(|(rect, _)| rect.contains((x, y).into()))?;
        if let Action::Page(start) = action {
            self.start.set(start);
        }
        Some(action)
    }

    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, phrases: &'static [QuickPhrase]) {
        if self.start.get() >= phrases.len() {
            self.start.set(0);
        }
        let mut targets = self.targets.borrow_mut();
        let mut x = area.x;
        let style = Style::default().fg(accent_color());
        let mut items = phrases
            .iter()
            .enumerate()
            .skip(self.start.get())
            .filter(|(_, p)| !p.label.trim().is_empty() && !p.text.trim().is_empty())
            .peekable();
        let mut next = None;
        while let Some((index, phrase)) = items.next() {
            let paging = items.peek().is_some() || self.start.get() > 0;
            let available =
                area.right()
                    .saturating_sub(x.saturating_add(if paging { 5 } else { 0 }));
            let label = phrase.label.trim().replace(char::is_control, " ");
            let mut line = Line::styled(format!("[{label}]"), style);
            if line.width() > usize::from(available) {
                if x != area.x {
                    next = Some(index);
                    break;
                }
                line = truncate_line_with_ellipsis_to_width(&line, usize::from(available));
            }
            let rect = Rect::new(x, area.y, line.width() as u16, 1);
            frame.render_widget(line, rect);
            targets.push((rect, Action::Phrase(&phrase.text)));
            x = rect.right().saturating_add(1);
        }
        if next.is_some() || self.start.get() > 0 {
            let rect = Rect::new(area.right() - 4, area.y, 4, 1);
            frame.render_widget(
                Line::styled(if next.is_some() { "[>>]" } else { "[<<]" }, style),
                rect,
            );
            targets.push((rect, Action::Page(next.unwrap_or(0))));
        } else if area.right().saturating_sub(x) >= 19 {
            frame.render_widget(
                Line::styled("左击发送 · 右击填入", Style::default().fg(dim_color())),
                Rect::new(x, area.y, 19, 1),
            );
        }
    }
}
