use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn render(tree: &Tree, width: u16, height: u16) -> String {
    render_columns(tree, width, height, 0..width)
}

fn render_columns(tree: &Tree, width: u16, height: u16, columns: std::ops::Range<u16>) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| tree.paint(frame, None)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            columns
                .clone()
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .replace(' ', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn dispatch_list(app: &mut App) {
    let command = app
        .tree
        .queued
        .take()
        .expect("expected remote list request");
    assert_eq!(command["op"], "list");
    assert!(app.tree.pending.replace(1).is_none());
}

fn assert_list_status(tree: &Tree, status: &str) {
    assert!(tree.open);
    for width in [42, 120] {
        let screen = render(tree, width, 24);
        assert!(screen.contains(status), "{screen}");
        assert!(
            !screen.contains("暂无事件") && !screen.contains("stale"),
            "{screen}"
        );
        if status != "加载中" {
            assert!(screen.contains("r重试"), "{screen}");
        }
    }
}

#[test]
fn remote_tree_hides_previous_list_until_success_and_retries_only_list() {
    let mut app = crate::tui::app::tests::create_test_app();
    app.is_remote = true;
    assert!(app.tree_slash("/tree"));
    dispatch_list(&mut app);
    app.receive_tree(json!({"tree":{"revision":"old","entries":[
        {"id":"old","role":"user","number":1,"text":"stale","current":true}
    ],"branches":[]}}));
    assert!(render(&app.tree, 120, 24).contains("stale"));
    assert!(app.tree_key(Key::Esc, KeyModifiers::empty()));
    assert!(app.tree_slash("/tree"));
    for error in ["会话正忙", "读取失败"] {
        assert_list_status(&app.tree, "加载中");
        dispatch_list(&mut app);
        assert_list_status(&app.tree, "加载中");
        app.receive_tree(json!({"error":error}));
        assert_list_status(&app.tree, error);
        assert!(app.tree_key(Key::Enter, KeyModifiers::empty()));
        assert_list_status(&app.tree, error);
        assert!(app.tree.queued.is_none());
        assert!(app.tree_key(Key::Char('r'), KeyModifiers::empty()));
        assert!(app.tree_key(Key::Char('r'), KeyModifiers::empty()));
    }
    dispatch_list(&mut app);
    app.receive_tree(json!({"tree":{"revision":"new","entries":[],"branches":[]}}));
    for width in [42, 120] {
        let screen = render(&app.tree, width, 24);
        assert!(screen.contains("暂无事件"), "{screen}");
        for stale in ["stale", "加载中", "读取失败", "r重试"] {
            assert!(!screen.contains(stale), "{screen}");
        }
    }
}

#[test]
fn escape_closes_remote_tree_during_loading_or_after_error() {
    for error in [None, Some("会话正忙"), Some("读取失败")] {
        let mut app = crate::tui::app::tests::create_test_app();
        app.is_remote = true;
        assert!(app.tree_slash("/tree"));
        dispatch_list(&mut app);
        if let Some(message) = error {
            app.tree_error(message.into());
        }
        assert_list_status(&app.tree, error.unwrap_or("加载中"));
        assert!(app.tree_key(Key::Esc, KeyModifiers::empty()));
        assert!(!app.tree.open && app.tree.queued.is_none());
    }
}

#[test]
fn escaping_a_pending_page_ignores_the_late_body() {
    let mut app = crate::tui::app::tests::create_test_app();
    app.tree = super::tree_key_tests::opened();
    app.tree.session = app.session.id.clone();
    app.tree.mode = Mode::Preview;
    app.tree.pending = Some(7);
    app.input = "draft".into();
    assert!(app.tree_key(Key::Esc, KeyModifiers::empty()));
    app.receive_tree(json!({"detail":{"id":"latest","revision":"v1","text":"late"}}));
    assert!(app.tree.open && app.tree.mode == Mode::Browse);
    assert!(app.tree.page.is_null());
    assert_eq!(app.input, "draft");
}

#[test]
fn full_text_scrolls_without_moving_selection_and_escape_restores_preview() {
    for width in [120, 42] {
        let mut tree = super::tree_key_tests::opened();
        let body = |tree: &Tree| {
            render_columns(tree, width, 28, if width == 120 { 72..120 } else { 0..42 })
        };
        let list = |tree: &Tree| render_columns(tree, 120, 28, 0..72);
        let before = body(&tree);
        if width == 120 {
            assert!(before.contains("只读预览"), "{before}");
        }
        tree.rows[tree.visible[tree.selected]].entry.truncated = true;
        let command = tree.key(Key::Char('v')).unwrap();
        assert_eq!(command["op"], "detail");
        assert_eq!(command["id"], "latest");
        let text = (0..60)
            .map(|n| format!("line{n:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        tree.page = json!({"id":"latest","revision":"v1","offset":0,"text":text});
        let top = body(&tree);
        assert!(top.contains("line00") && !top.contains("line59"), "{top}");
        if width == 120 {
            assert!(top.lines().any(|line| line.starts_with("全文")), "{top}");
            let left = list(&tree);
            assert!(
                left.contains("question") && left.contains("answer") && !left.contains("line00"),
                "{left}"
            );
        }
        assert!(tree.key(Key::Down).is_none());
        let down = body(&tree);
        assert!(
            !down.contains("line00") && down.contains("line01"),
            "{down}"
        );
        assert_eq!(selected_id(&tree), "latest");
        if width == 120 {
            let left = list(&tree);
            assert!(
                left.contains("question") && left.contains("answer"),
                "{left}"
            );
        }
        assert!(tree.key(Key::Up).is_none());
        assert_eq!(body(&tree), top);
        assert!(tree.key(Key::Esc).is_none());
        assert!(tree.open && tree.mode == Mode::Browse);
        assert_eq!(selected_id(&tree), "latest");
        assert_eq!(body(&tree), before);
    }
}

fn search(tree: &mut Tree, query: &str) {
    assert!(tree.key(Key::Char('/')).is_none());
    for c in query.chars() {
        assert!(tree.key(Key::Char(c)).is_none());
    }
    assert!(tree.mode == Mode::Search);
    assert_eq!(tree.query, query);
}

fn selected_id(tree: &Tree) -> &str {
    &tree.rows[tree.visible[tree.selected]].entry.id
}

#[test]
fn search_previews_tool_output_while_typing() {
    let mut tree = super::tree_key_tests::opened();
    search(&mut tree, "out");
    assert_eq!(selected_id(&tree), "tail");
    let screen = render(&tree, 120, 28);
    assert!(screen.contains("只读预览"), "{screen}");
    assert!(screen.contains("output"), "{screen}");
}

#[test]
fn narrow_search_shows_no_matches() {
    let mut tree = super::tree_key_tests::opened();
    search(
        &mut tree,
        "在很长的中文搜索关键词中继续输入并保留最后的文字尾部",
    );
    assert!(tree.visible.is_empty());
    let screen = render(&tree, 42, 24);
    assert!(screen.contains("没有匹配"), "{screen}");
    assert!(
        screen.contains("尾部▏") && !screen.contains("Enter定位"),
        "{screen}"
    );
}

#[test]
fn cancelling_tool_search_restores_message_filter_and_selection() {
    let mut tree = super::tree_key_tests::opened();
    tree.key(Key::Char('f'));
    tree.key(Key::End);
    assert_eq!(tree.filter, 1);
    assert_eq!(selected_id(&tree), "latest");
    let messages = tree.visible.clone();
    search(&mut tree, "out");
    assert_eq!(selected_id(&tree), "tail");
    assert!(tree.key(Key::Esc).is_none());
    assert!(tree.open && tree.mode == Mode::Browse && tree.query.is_empty());
    assert_eq!(tree.filter, 1);
    assert_eq!(tree.visible, messages);
    assert_eq!(selected_id(&tree), "latest");
}

#[test]
fn enter_keeps_navigated_hit_until_escape_restores_original_selection() {
    let mut tree = super::tree_key_tests::opened();
    assert_eq!(selected_id(&tree), "latest");
    search(&mut tree, "ou");
    assert_eq!(selected_id(&tree), "old");
    for (key, id) in [(Key::Down, "tail"), (Key::Up, "old"), (Key::Down, "tail")] {
        assert!(tree.key(key).is_none());
        assert!(tree.mode == Mode::Search);
        assert_eq!(selected_id(&tree), id);
    }
    assert!(tree.key(Key::Enter).is_none());
    assert!(tree.open && tree.mode == Mode::Browse);
    assert_eq!(tree.query, "ou");
    assert_eq!(selected_id(&tree), "tail");
    assert!(tree.key(Key::Esc).is_none());
    assert!(tree.open && tree.mode == Mode::Browse && tree.query.is_empty());
    assert_eq!(selected_id(&tree), "latest");
}
