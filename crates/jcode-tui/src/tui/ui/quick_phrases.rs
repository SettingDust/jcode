use super::*;
use crate::config::QuickPhrase;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct QuickPhraseBar {
    start: Cell<usize>,
    hovered: Cell<Option<Rect>>,
    targets: RefCell<Vec<(Rect, Action)>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Phrase(&'static str),
    Page(usize),
    JumpToBottom,
}

impl QuickPhraseBar {
    pub(super) fn clear(&self) {
        self.targets.borrow_mut().clear();
    }

    pub(crate) fn update_hover(&self, x: u16, y: u16) -> bool {
        let target = self
            .targets
            .borrow()
            .iter()
            .find_map(|(rect, _)| rect.contains((x, y).into()).then_some(*rect));
        self.hovered.replace(target) != target
    }

    pub(crate) fn clear_hover(&self) {
        self.hovered.set(None);
    }

    pub(crate) fn jump_hit(&self, x: u16, y: u16) -> bool {
        self.targets.borrow().first().is_some_and(|(rect, action)| {
            *action == Action::JumpToBottom && rect.contains((x, y).into())
        })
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

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        mut area: Rect,
        phrases: &'static [QuickPhrase],
        jump_to_bottom: bool,
    ) {
        if self.start.get() >= phrases.len() {
            self.start.set(0);
        }
        let mut targets = self.targets.borrow_mut();
        let mut x = area.x;
        let style = Style::default().fg(accent_color());
        if jump_to_bottom {
            // Reserve the button before laying out phrases and their page control.
            let mut label = Line::from("↓ 回到底部");
            let reserve = if phrases.is_empty() { 0 } else { 11 };
            if label.width() + 2 + reserve > usize::from(area.width) {
                label = Line::from("↓");
            }
            let width = label.width() as u16 + 2;
            let remaining = area.width - width;
            let standalone = phrases.is_empty() || remaining < 11;
            let offset = if standalone { remaining / 2 } else { remaining };
            let rect = Rect::new(area.x + offset, area.y, width, 1);
            if standalone {
                frame.render_widget(section_rule(area.width), area);
            }
            self.draw_button(frame, rect, label, style.bold());
            targets.push((rect, Action::JumpToBottom));
            if standalone {
                return;
            }
            area.width = remaining - 1;
        }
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
            let mut line = Line::from(label);
            if line.width() + 2 > usize::from(available) {
                if x != area.x {
                    next = Some(index);
                    break;
                }
                line = truncate_line_with_ellipsis_to_width(
                    &line,
                    usize::from(available.saturating_sub(2)),
                );
            }
            let rect = Rect::new(x, area.y, line.width() as u16 + 2, 1);
            self.draw_button(frame, rect, line, style);
            targets.push((rect, Action::Phrase(&phrase.text)));
            x = rect.right().saturating_add(1);
        }
        if next.is_some() || self.start.get() > 0 {
            let rect = Rect::new(area.right() - 4, area.y, 4, 1);
            let label = if next.is_some() { ">>" } else { "<<" };
            self.draw_button(frame, rect, Line::from(label), style);
            targets.push((rect, Action::Page(next.unwrap_or(0))));
        }
        if self
            .hovered
            .get()
            .is_some_and(|rect| !targets.iter().any(|(target, _)| *target == rect))
        {
            self.clear_hover();
        }
    }

    fn draw_button(&self, frame: &mut Frame, rect: Rect, mut label: Line<'_>, style: Style) {
        // Reserve both bracket cells even on hover so adjacent targets never move.
        let hovered = self.hovered.get() == Some(rect);
        let (left, right, style) = if hovered {
            // Tint both ends of a high-contrast pair. The final theme pass flips
            // the pair together on light terminals, independent of ANSI white.
            let accent = accent_color();
            (
                " ",
                " ",
                style
                    .fg(blend_color(Color::Rgb(255, 255, 255), accent, 0.22))
                    .bg(blend_color(Color::Rgb(0, 0, 0), accent, 0.30))
                    .add_modifier(ratatui::style::Modifier::BOLD),
            )
        } else {
            ("[", "]", style)
        };
        label.spans.insert(0, Span::raw(left));
        label.spans.push(Span::raw(right));
        frame.render_widget(label.style(style), rect);
    }
}

#[test]
fn jump_to_bottom_reserves_cells_before_paging_phrases() {
    let bar = QuickPhraseBar::default();
    let phrases = &crate::config::config().display.quick_phrases;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 1)).unwrap();
    terminal.draw(|frame| {
        bar.draw(frame, Rect::new(0, 0, 20, 1), phrases, true);
    }).unwrap();
    assert_eq!(terminal.backend().buffer()[(18, 0)].symbol(), "↓");
    assert_eq!(bar.click(18, 0), Some(Action::JumpToBottom));
    assert_eq!(bar.click(16, 0), None);
    assert!(matches!(bar.click(14, 0), Some(Action::Page(_))));

    bar.clear();
    terminal.draw(|frame| {
        bar.draw(frame, Rect::new(0, 0, 20, 1), &[], true);
    }).unwrap();
    assert_eq!(bar.click(18, 0), None);
    assert_eq!(bar.click(10, 0), Some(Action::JumpToBottom));
    assert_eq!(terminal.backend().buffer()[(5, 0)].symbol(), "↓");
}
