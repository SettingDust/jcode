//! ConPTY can strip bracketed-paste delimiters before ReadConsoleInputW.
//! Herdr then delivers CR as Enter and LF as Ctrl+Enter, including both
//! for CRLF. Reassemble a burst before either key can submit a message.
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const GAP: Duration = Duration::from_millis(8);
// A large paste may cross several ConPTY writes. Only extend the wait
// after a multiline burst is confirmed, never for a single keystroke.
const PASTE_GAP: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct WindowsPaste {
    held: Vec<Event>,
    ready: VecDeque<Event>,
    deadline: Option<Instant>,
    multiline: bool,
    text: String,
    cr: bool,
}

fn character(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if !c.is_control() && KeyModifiers::SHIFT.contains(key.modifiers) => {
            Some(c)
        }
        KeyCode::Tab if key.modifiers.is_empty() => Some('\t'),
        KeyCode::Enter if key.modifiers.is_empty() => Some('\r'),
        KeyCode::Enter if key.modifiers == KeyModifiers::CONTROL => Some('\n'),
        _ => None,
    }
}

impl WindowsPaste {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn flush(&mut self) {
        if self.multiline && self.held.is_empty() {
            self.ready
                .push_back(Event::Paste(std::mem::take(&mut self.text)));
        } else {
            self.ready.extend(self.held.drain(..));
            self.text.clear();
        }
        self.deadline = None;
        self.multiline = false;
        self.cr = false;
    }

    // Only expire after checking the console. A busy UI may have yielded
    // between two reads even though more of the same paste is already queued.
    pub(super) fn idle(&mut self, now: Instant) {
        if self.deadline.is_some_and(|end| now >= end) {
            self.flush();
        }
    }

    pub(super) fn next(&mut self, input: &mut VecDeque<Event>, now: Instant) -> Option<Event> {
        while self.ready.is_empty() {
            let event = input.pop_front()?;
            if let Event::Key(key) = &event {
                if key.kind == KeyEventKind::Release && self.deadline.is_some() {
                    if !self.held.is_empty() {
                        self.held.push(event);
                    }
                    continue;
                }
                if key.kind == KeyEventKind::Press
                    && let Some(c) = character(key)
                {
                    // Until a second press confirms a multiline burst, retain
                    // the original events so isolated Enter and Tab keep their bindings.
                    self.multiline |= matches!(c, '\r' | '\n');
                    if self.multiline && !self.text.is_empty() {
                        self.held.clear();
                    } else {
                        self.held.push(event);
                    }
                    if !(self.cr && c == '\n') {
                        self.text.push(if c == '\r' { '\n' } else { c });
                    }
                    self.cr = c == '\r';
                    self.deadline = Some(now + if self.held.is_empty() { PASTE_GAP } else { GAP });
                    continue;
                }
            }
            self.flush();
            self.ready.push_back(event);
        }
        self.ready.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(c: char) -> Event {
        let (code, modifiers) = match c {
            '\r' => (KeyCode::Enter, KeyModifiers::NONE),
            '\n' => (KeyCode::Enter, KeyModifiers::CONTROL),
            '\t' => (KeyCode::Tab, KeyModifiers::NONE),
            _ => (KeyCode::Char(c), KeyModifiers::NONE),
        };
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn conpty_newlines_are_one_paste_then_manual_enter() {
        for newline in ["\r", "\n", "\r\n"] {
            let mut filter = WindowsPaste::default();
            let mut now = Instant::now();
            let mut input = VecDeque::new();
            for c in ["中", "\t文", "", "末行", ""].join(newline).chars() {
                let Event::Key(mut press) = key(c) else {
                    unreachable!()
                };
                input.push_back(Event::Key(press));
                press.kind = KeyEventKind::Release;
                input.push_back(Event::Key(press));
                assert_eq!(filter.next(&mut input, now), None);
                now += Duration::from_millis(1);
            }
            now = filter.deadline().unwrap();
            filter.idle(now);
            assert_eq!(
                filter.next(&mut input, now),
                Some(Event::Paste("中\n\t文\n\n末行\n".into()))
            );
            input.push_back(key('\r'));
            assert_eq!(filter.next(&mut input, now), None);
            filter.idle(now + GAP);
            assert_eq!(filter.next(&mut input, now + GAP), Some(key('\r')));
            assert_eq!(filter.next(&mut input, now + GAP), None);
        }
    }

    #[test]
    fn typing_shortcuts_and_native_paste_keep_their_order() {
        let now = Instant::now();
        let mut filter = WindowsPaste::default();
        let expected = [
            key('a'),
            key('b'),
            Event::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            Event::Paste("a\nb".into()),
        ];
        let mut input = VecDeque::from(expected.clone());
        for event in expected {
            assert_eq!(filter.next(&mut input, now), Some(event));
        }
        input.push_back(key('\n'));
        assert_eq!(filter.next(&mut input, now), None);
        filter.idle(now + GAP);
        assert_eq!(filter.next(&mut input, now + GAP), Some(key('\n')));
    }
}
