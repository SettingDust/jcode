use super::super::{RemoteConnection, apply_terminal_event};
use super::create_test_app;
use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn quick_phrase_clicks_use_rendered_cells_and_keep_the_draft() {
    let _lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.is_remote = true;
    app.is_processing = true;
    app.queue_mode = true;
    app.input = "甲乙".into();
    app.cursor_pos = "甲".len();
    app.pending_images
        .push(("image/png".into(), "draft".into()));
    let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    let row = (0..25)
        .find(|&y| terminal.backend().buffer()[(1, y)].symbol() == "提")
        .unwrap();
    assert_eq!(terminal.backend().buffer()[(8, row)].symbol(), "推");
    let click = |kind, column| {
        Some(Ok(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })))
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut remote = RemoteConnection::dummy();
        apply_terminal_event(
            &mut app,
            &mut terminal,
            &mut remote,
            click(MouseEventKind::Down(MouseButton::Right), 9),
        )
        .await
        .unwrap();
        assert_eq!(app.input, "甲把本地提交推送到远端乙");
        assert!(app.queued_messages().is_empty());
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            apply_terminal_event(&mut app, &mut terminal, &mut remote, click(kind, 2))
                .await
                .unwrap();
        }
        assert_eq!(app.queued_messages(), ["提交改动"]);
        assert_eq!(app.input, "甲把本地提交推送到远端乙");
        assert_eq!(app.cursor_pos, app.input.len() - "乙".len());
        assert_eq!(app.pending_images.len(), 1);
        app.undo_input_change();
        assert_eq!(app.input, "甲乙");
        app.help_scroll = Some(0);
        terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
        apply_terminal_event(
            &mut app,
            &mut terminal,
            &mut remote,
            click(MouseEventKind::Down(MouseButton::Left), 2),
        )
        .await
        .unwrap();
        assert_eq!(app.queued_messages().len(), 1);
    });
}

#[test]
fn quick_phrase_pages_wrap_and_local_send_preserves_input() {
    use crate::tui::app::input;
    let _lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.input = "草稿".into();
    app.cursor_pos = app.input.len();
    let mut terminal = Terminal::new(TestBackend::new(24, 25)).unwrap();
    let render = |app: &crate::tui::app::App, terminal: &mut Terminal<TestBackend>| {
        terminal.draw(|f| crate::tui::ui::draw(f, app)).unwrap();
    };
    render(&app, &mut terminal);
    let row = (0..25)
        .find(|&y| terminal.backend().buffer()[(21, y)].symbol() == ">")
        .unwrap();
    let click = |column| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let mut pages = 0;
    loop {
        let last = terminal.backend().buffer()[(21, row)].symbol() == "<";
        assert!(input::dispatch_mouse_event(&mut app, click(21)).is_none());
        render(&app, &mut terminal);
        pages += 1;
        assert!(pages <= 9);
        if last {
            break;
        }
    }
    assert!(pages > 1);
    assert_eq!(terminal.backend().buffer()[(1, row)].symbol(), "提");
    let draft = input::dispatch_mouse_event(&mut app, click(1)).unwrap();
    input::handle_enter(&mut app);
    input::finish_quick_phrase(&mut app, draft);
    assert_eq!(app.display_messages().last().unwrap().content, "提交改动");
    assert_eq!(app.input, "草稿");
}

#[test]
fn quick_phrase_disconnected_click_queues_but_login_suppresses_it() {
    let _lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    app.is_remote = true;
    let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    let row = (0..25)
        .find(|&y| terminal.backend().buffer()[(1, y)].symbol() == "提")
        .unwrap();
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 1,
        row,
        modifiers: KeyModifiers::NONE,
    });
    super::super::handle_terminal_event_while_disconnected(
        &mut app,
        &mut terminal,
        Some(Ok(click.clone())),
    )
    .unwrap();
    assert_eq!(app.queued_messages(), ["提交改动"]);
    app.pending_login = Some(crate::tui::app::PendingLogin::AutoApiKey);
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    assert_ne!(terminal.backend().buffer()[(1, row)].symbol(), "提");
    super::super::handle_terminal_event_while_disconnected(
        &mut app,
        &mut terminal,
        Some(Ok(click)),
    )
    .unwrap();
    assert_eq!(app.queued_messages().len(), 1);
    assert!(app.pending_login.is_some());
}

#[test]
fn quick_phrase_hover_highlights_only_the_button_and_clears_on_exit() {
    use ratatui::style::Modifier;
    let _lock = crate::tui::ui::render_state_test_lock();
    let mut app = create_test_app();
    let mut terminal = Terminal::new(TestBackend::new(120, 25)).unwrap();
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    let row = (0..25)
        .find(|&y| terminal.backend().buffer()[(1, y)].symbol() == "提")
        .unwrap();
    let original = terminal.backend().buffer().clone();
    assert!((68..120).all(|x| original[(x, row)].symbol().trim().is_empty()));
    assert!(app.update_mouse_hover(2, row));
    assert!(!app.update_mouse_hover(4, row));
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    let hovered = terminal.backend().buffer();
    let highlight = hovered[(1, row)].bg;
    assert_ne!(highlight, original[(1, row)].bg);
    assert_ne!(highlight, original[(1, row)].fg);
    for mode in [
        jcode_tui_style::ThemeMode::Dark,
        jcode_tui_style::ThemeMode::Light,
    ] {
        let mut display = hovered.clone();
        jcode_tui_style::adapt_buffer(&mut display, mode);
        let cell = &display[(1, row)];
        let rgb = |c| jcode_tui_style::theme::color_to_floats(c, (128., 128., 128.));
        let (ink, paper) = (rgb(cell.fg), rgb(cell.bg));
        let (light, dark) = if mode == jcode_tui_style::ThemeMode::Light {
            (paper, ink)
        } else {
            (ink, paper)
        };
        assert!(light.0.min(light.1).min(light.2) - dark.0.max(dark.1).max(dark.2) >= 110.);
    }
    for x in [0, 1, 3, 5] {
        assert_eq!(hovered[(x, row)].bg, highlight);
    }
    assert_eq!(hovered[(6, row)], original[(6, row)]);
    for x in [0, 5] {
        assert_eq!(hovered[(x, row)].symbol(), " ");
    }
    for x in [1, 3] {
        let cell = &hovered[(x, row)];
        assert_eq!(cell.symbol(), original[(x, row)].symbol());
        assert_ne!(cell.fg, original[(x, row)].fg);
        assert!(cell.modifier.contains(Modifier::BOLD));
        assert!(!cell.modifier.contains(Modifier::REVERSED));
    }
    assert_eq!(hovered[(7, row)], original[(7, row)]);
    assert!(app.update_mouse_hover(8, row));
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    assert_eq!(terminal.backend().buffer()[(1, row)], original[(1, row)]);
    assert_eq!(terminal.backend().buffer()[(0, row)].symbol(), "[");
    assert_eq!(terminal.backend().buffer()[(7, row)].symbol(), " ");
    assert_eq!(terminal.backend().buffer()[(8, row)].bg, highlight);
    assert!(app.update_mouse_hover(6, row));
    terminal.draw(|f| crate::tui::ui::draw(f, &app)).unwrap();
    assert_eq!(terminal.backend().buffer()[(8, row)], original[(8, row)]);
}
