use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn render(tree: &Tree, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| tree.paint(frame, None)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .replace(' ', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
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
