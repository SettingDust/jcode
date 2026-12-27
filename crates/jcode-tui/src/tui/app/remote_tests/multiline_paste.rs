use super::super::{RemoteConnection, apply_terminal_event};
use super::create_test_app;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

fn assert_paste_then_enter(paste: &str, visible: &str) {
    let mut app = create_test_app();
    app.is_remote = true;
    app.is_processing = true;
    app.queue_mode = true;
    app.input = "甲乙".into();
    app.cursor_pos = "甲".len();
    let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut remote = RemoteConnection::dummy();
        apply_terminal_event(
            &mut app,
            &mut terminal,
            &mut remote,
            Some(Ok(Event::Paste(paste.into()))),
        )
        .await
        .unwrap();
        assert!(app.queued_messages().is_empty());
        assert_eq!(app.input, format!("甲{visible}乙"));
        assert_eq!(app.cursor_pos, "甲".len() + visible.len());

        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        apply_terminal_event(&mut app, &mut terminal, &mut remote, Some(Ok(enter)))
            .await
            .unwrap();
        assert_eq!(app.queued_messages(), [format!("甲{paste}乙")]);
        assert!(app.input.is_empty());
    });
}

#[test]
fn paste_enter_queues_multiline_draft_once_while_processing() {
    let paste = "第一行\n第二行\n第三行";
    assert_paste_then_enter(paste, paste);
}

#[test]
fn paste_enter_expands_placeholder_before_queueing_while_processing() {
    assert_paste_then_enter("1\n2\n3\n4\n5\n6", "[pasted 6 lines]");
}
