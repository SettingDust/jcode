use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn session() -> SessionInfo {
    let now = chrono::Utc::now();
    SessionInfo {
        id: "composer".into(),
        parent_id: None,
        short_name: "fox".into(),
        icon: "🦊".into(),
        title: "Composer".into(),
        message_count: 99,
        user_message_count: 8,
        assistant_message_count: 91,
        created_at: now,
        last_message_time: now,
        last_active_at: None,
        working_dir: None,
        model: None,
        provider_key: None,
        is_canary: false,
        is_debug: false,
        saved: false,
        save_label: None,
        status: SessionStatus::default(),
        needs_catchup: false,
        estimated_tokens: 0,
        first_user_prompt: None,
        messages_preview: vec![],
        search_index: String::new(),
        server_name: None,
        server_icon: None,
        source: SessionSource::Jcode,
        resume_target: ResumeTarget::JcodeSession {
            session_id: "composer".into(),
        },
        external_path: None,
        user_intention: None,
        todo_statuses: Vec::new(),
    }
}

#[test]
fn preview_composer_matches_live_wrapper_styles_and_narrow_width_behavior() {
    for width in [0, 1, 2, 3, 4, 8, 80] {
        let mut actual = Terminal::new(TestBackend::new(84, 2)).unwrap();
        let mut expected = Terminal::new(TestBackend::new(84, 2)).unwrap();
        let area = Rect::new(2, 1, width, 1);
        actual
            .draw(|frame| {
                crate::tui::ui::input_ui::draw_preview_input(frame, area);
            })
            .unwrap();
        expected
            .draw(|frame| {
                if width > 2 {
                    let (lines, _, _) = crate::tui::ui::input_ui::wrap_input_text(
                        "",
                        0,
                        width as usize - 2,
                        "> ",
                        jcode_tui_style::theme::user_color(),
                        2,
                    );
                    frame.render_widget(Paragraph::new(lines), area);
                }
            })
            .unwrap();
        assert_eq!(
            actual.backend().buffer(),
            expected.backend().buffer(),
            "width={width}"
        );
    }
}

#[test]
fn preview_reserves_idle_status_composer_and_footer_without_losing_last_transcript_row() {
    for height in 0..16 {
        let mut terminal = Terminal::new(TestBackend::new(60, 18)).unwrap();
        let area = Rect::new(2, 1, 50, height);
        let session = session();
        terminal
            .draw(|frame| {
                let transcript = draw(frame, area, &session, None);
                assert!(transcript.y >= area.y);
                assert!(transcript.bottom() <= area.bottom());
                if height > 0 {
                    assert!(transcript.height >= 1);
                }
                if height >= 8 {
                    assert_eq!(transcript.bottom(), area.bottom() - 3);
                    let cell = &frame.buffer_mut()[(area.x, area.bottom() - 2)];
                    assert_eq!(cell.symbol(), ">");
                }
            })
            .unwrap();
    }
}
