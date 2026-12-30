use super::App;
use crossterm::event::{KeyCode as Key, KeyModifiers};
use jcode_tui_style::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

#[derive(Deserialize)]
struct Entry {
    id: String,
    role: String,
    text: String,
    intent: Option<String>,
    #[serde(rename = "isError")]
    is_error: Option<bool>,
    current: bool,
    number: Option<usize>,
}
#[derive(Deserialize)]
struct Branch {
    id: String,
    parent: Option<String>,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Snapshot {
    revision: String,
    entries: Vec<Entry>,
    branches: Vec<Branch>,
}
struct Row {
    entry: Entry,
    branch: Option<String>,
    depth: usize,
    head: bool,
    count: usize,
}
#[derive(Default, PartialEq, Clone, Copy)]
enum Mode {
    #[default]
    Browse,
    Search,
    Preview,
    Choices(usize),
    Confirm(bool),
}
#[derive(Default)]
pub(super) struct Tree {
    open: bool,
    revision: String,
    rows: Vec<Row>,
    visible: Vec<usize>,
    selected: usize,
    expanded: HashSet<String>,
    query: String,
    mode: Mode,
    notice: String,
    escape: Option<Instant>,
    pub(super) queued: Option<Value>,
    pub(super) pending: Option<u64>,
    pub(super) replacing: bool,
    session: String,
    pub(super) jump: super::tree_jump::Jump,
    bookmark: Option<(String, String, Option<String>)>,
}
impl Tree {
    fn load(&mut self, s: Snapshot, number: Option<usize>) {
        self.rows.clear();
        self.revision = s.revision;
        self.mode = Mode::Browse;
        self.query.clear();
        self.expanded.clear();
        self.notice.clear();
        let mut children = HashMap::<Option<String>, Vec<Branch>>::new();
        for b in s.branches {
            children.entry(b.parent.clone()).or_default().push(b);
        }
        let mut stack: Vec<_> = s
            .entries
            .into_iter()
            .rev()
            .map(|entry| Row {
                entry,
                branch: None,
                depth: 0,
                head: false,
                count: 0,
            })
            .collect();
        let mut parent = None;
        let mut depth = 1;
        loop {
            for b in children
                .remove(&parent)
                .unwrap_or_default()
                .into_iter()
                .rev()
            {
                let count = b.entries.len();
                for (i, entry) in b.entries.into_iter().enumerate().rev() {
                    stack.push(Row {
                        entry,
                        branch: Some(b.id.clone()),
                        depth,
                        head: i == 0,
                        count,
                    });
                }
            }
            let Some(row) = stack.pop() else { break };
            parent = Some(row.entry.id.clone());
            depth = row.depth + 1;
            self.rows.push(row);
        }
        self.locate(number);
        if number.is_none()
            && let Some((session, id, branch)) = self.bookmark.take()
            && session == self.session
            && let Some(index) = self
                .rows
                .iter()
                .position(|r| r.entry.id == id && r.branch == branch)
        {
            // A search hit can be inside several collapsed forks.
            let mut depth = self.rows[index].depth;
            for (i, row) in self.rows[..=index].iter().enumerate().rev() {
                if depth == 0 {
                    break;
                }
                if row.depth == depth && row.head {
                    if i != index {
                        self.expanded.insert(row.branch.clone().unwrap());
                    }
                    depth -= 1;
                }
            }
            self.rebuild();
            if let Some(pos) = self.visible.iter().position(|&i| i == index) {
                self.selected = pos;
            }
        }
        self.bookmark = None;
    }

    pub(super) fn finish_jump(&mut self) {
        if !self.open {
            return;
        }
        self.bookmark = self.visible.get(self.selected).map(|&index| {
            let row = &self.rows[index];
            (
                self.session.clone(),
                row.entry.id.clone(),
                row.branch.clone(),
            )
        });
        self.mode = Mode::Browse;
        self.open = false;
    }
    fn locate(&mut self, number: Option<usize>) {
        self.query.clear();
        self.rebuild();
        let pos = self.visible.iter().position(|&i| {
            let r = &self.rows[i];
            r.branch.is_none() && number.map_or(r.entry.current, |n| r.entry.number == Some(n))
        });
        self.selected = pos.unwrap_or_else(|| self.visible.len().saturating_sub(1));
        if number.is_some() && pos.is_none() {
            self.notice = "未找到该消息编号".into();
        }
    }
    fn rebuild(&mut self) {
        self.visible.clear();
        let mut hidden = usize::MAX;
        let q = self.query.to_lowercase();
        for (i, r) in self.rows.iter().enumerate() {
            if !q.is_empty() {
                if r.entry.text.to_lowercase().contains(&q)
                    || r.entry.role.to_lowercase().contains(&q)
                {
                    self.visible.push(i);
                }
                continue;
            }
            if r.depth < hidden || (r.depth == hidden && r.head) {
                hidden = usize::MAX;
                if r.head && !self.expanded.contains(r.branch.as_ref().unwrap()) {
                    hidden = r.depth;
                }
                self.visible.push(i);
            }
        }
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }
    fn range(&self, index: usize) -> std::ops::Range<usize> {
        let r = &self.rows[index];
        if r.depth == 0 {
            // A sibling fork at the retained event is not part of the removed suffix.
            let start = if r.entry.role == "user" {
                index
            } else {
                (index + 1..self.rows.len())
                    .find(|&j| self.rows[j].depth == 0)
                    .unwrap_or(self.rows.len())
            };
            return start..self.rows.len();
        }
        let start = (0..=index)
            .rev()
            .find(|&i| self.rows[i].head && self.rows[i].branch == r.branch)
            .unwrap_or(index);
        let end = (index + 1..self.rows.len())
            .find(|&i| {
                let x = &self.rows[i];
                x.depth < r.depth || (x.depth == r.depth && x.head)
            })
            .unwrap_or(self.rows.len());
        start..end
    }
    fn key(&mut self, key: Key) -> Option<Value> {
        self.notice.clear();
        if self.mode == Mode::Search {
            match key {
                Key::Esc => {
                    self.query.clear();
                    self.mode = Mode::Browse
                }
                Key::Enter => self.mode = Mode::Browse,
                Key::Char(c) => self.query.push(c),
                Key::Backspace => {
                    self.query.pop();
                }
                _ => return None,
            }
            self.selected = 0;
            self.rebuild();
            return None;
        }
        if key == Key::Esc {
            if self.mode != Mode::Browse {
                self.mode = Mode::Browse;
            } else if !self.query.is_empty() {
                self.query.clear();
                self.rebuild();
            } else {
                self.finish_jump();
            }
            return None;
        }
        if self.mode == Mode::Browse {
            match key {
                Key::Char('/') => {
                    self.query.clear();
                    self.mode = Mode::Search;
                    self.rebuild()
                }
                Key::Char('g') => self.locate(None),
                Key::Up | Key::Char('k') => self.selected = self.selected.saturating_sub(1),
                Key::Down | Key::Char('j') => {
                    self.selected = (self.selected + 1).min(self.visible.len().saturating_sub(1))
                }
                Key::Home => self.selected = 0,
                Key::End => self.selected = self.visible.len().saturating_sub(1),
                _ => {}
            }
        }
        let &index = self.visible.get(self.selected)?;
        let r = &self.rows[index];
        let branch = r.branch.is_some();
        let last = if branch { 1 } else { 2 };
        let op = match (self.mode, key) {
            (Mode::Browse, Key::Char('o')) if branch => {
                self.mode = Mode::Preview;
                return None;
            }
            (Mode::Preview, Key::Char('o')) => {
                self.mode = Mode::Browse;
                return None;
            }
            (Mode::Browse, Key::Char('o')) if r.entry.role == "summary" => {
                self.mode = Mode::Preview;
                return None;
            }
            (Mode::Browse, Key::Char('o')) => {
                return Some(json!({
                    "op": "jump",
                    "revision": self.revision,
                    "id": r.entry.id,
                    "number": r.entry.number,
                }));
            }
            (Mode::Browse, Key::Left | Key::Right | Key::Char(' ')) if branch => {
                let id = r.branch.clone().unwrap();
                let fold =
                    key == Key::Left || (key == Key::Char(' ') && self.expanded.contains(&id));
                if fold {
                    self.expanded.remove(&id);
                } else {
                    self.expanded.insert(id.clone());
                }
                self.rebuild();
                self.selected = self
                    .visible
                    .iter()
                    .position(|&i| self.rows[i].branch.as_ref() == Some(&id))
                    .unwrap_or(self.selected);
                return None;
            }
            (Mode::Browse, Key::Enter) => {
                self.mode = Mode::Choices(0);
                return None;
            }
            (Mode::Choices(i), Key::Up | Key::Left) => {
                self.mode = Mode::Choices(i.saturating_sub(1));
                return None;
            }
            (Mode::Choices(i), Key::Down | Key::Right) => {
                self.mode = Mode::Choices((i + 1).min(last));
                return None;
            }
            (Mode::Choices(i), Key::Enter) if i == last => {
                self.mode = Mode::Confirm(false);
                return None;
            }
            (Mode::Choices(i), Key::Enter) => {
                if branch {
                    "switch"
                } else if i == 0 {
                    "keep"
                } else {
                    "summary"
                }
            }
            (Mode::Confirm(_), Key::Left | Key::Right) => {
                self.mode = Mode::Confirm(key == Key::Right);
                return None;
            }
            (Mode::Confirm(false), Key::Enter) => {
                self.mode = Mode::Browse;
                return None;
            }
            (Mode::Confirm(true), Key::Enter) => {
                if branch {
                    "delete"
                } else {
                    "drop"
                }
            }
            _ => return None,
        };
        self.mode = Mode::Browse;
        Some(
            json!({"op":op,"revision":self.revision,"id":r.branch.as_ref().unwrap_or(&r.entry.id)}),
        )
    }
}
impl App {
    pub(super) fn tree_slash(&mut self, text: &str) -> bool {
        let mut words = text.split_whitespace();
        if !matches!(words.next(), Some("/tree" | "/rewind")) || text == "/rewind undo" {
            return false;
        }
        let number = match words.next() {
            None => None,
            Some(n) => match n.parse::<usize>() {
                Ok(i) if i > 0 && words.next().is_none() => Some(i),
                _ => {
                    self.set_status_notice("Usage: /tree [N] · /rewind undo");
                    return true;
                }
            },
        };
        self.tree_number = number;
        self.tree.open = !self.herdr_panels.get_mut().request("tree");
        self.tree_snapshot = None;
        self.send_tree_command(json!({"op":"list","revision":"","id":""}));
        true
    }
    pub(super) fn tree_key(&mut self, key: Key, mods: KeyModifiers) -> bool {
        if !self.tree.open {
            if key != Key::Esc || !mods.is_empty() {
                self.tree.escape = None;
            }
            return false;
        }
        if self.tree.pending.is_some() || self.tree.queued.is_some() {
            if key == Key::Esc {
                self.tree.open = false;
            }
            return true;
        }
        if let Some(cmd) = self.tree.key(key) {
            self.send_tree_command(cmd);
        }
        true
    }
    pub(super) fn tree_escape(&mut self) {
        if self.input.is_empty() && !self.is_processing {
            if self
                .tree
                .escape
                .take()
                .is_some_and(|t| t.elapsed().as_millis() <= 500)
            {
                self.tree_slash("/tree");
            } else {
                self.tree.escape = Some(Instant::now());
            }
        } else {
            self.tree.escape = None;
        }
    }
    pub(super) fn send_tree_command(&mut self, command: Value) {
        if self.tree.pending.is_some() || self.tree.queued.is_some() {
            return;
        }
        if command["op"] == "jump" {
            self.jump_to_tree_event(&command);
            return;
        }
        if self.is_processing && command["op"] != "list" {
            self.tree_error("请等待当前回复结束".into());
            return;
        }
        self.tree.session = self
            .remote_session_id
            .as_ref()
            .unwrap_or(&self.session.id)
            .clone();
        self.tree.notice = "加载中…".into();
        if self.is_remote {
            self.tree.queued = Some(command);
            return;
        }
        match self.session.session_tree(&command) {
            Ok(data) => {
                if data["changed"] == true {
                    self.rewind_undo_snapshot = None;
                    crate::session_telemetry::clear_context(&self.session.id);
                    self.restore_local_usage();
                    self.provider_session_id = None;
                    let messages = self.session.messages_for_provider_uncached();
                    self.replace_provider_messages(messages);
                    self.clear_display_messages();
                    self.clear_streaming_render_state();
                    for rendered in crate::session::render_messages(&self.session) {
                        self.push_display_message(super::DisplayMessage {
                            role: rendered.role,
                            content: rendered.content,
                            tool_calls: rendered.tool_calls,
                            duration_secs: None,
                            title: None,
                            tool_data: rendered.tool_data,
                        });
                    }
                    self.follow_chat_bottom();
                }
                self.receive_tree(data);
            }
            Err(e) => self.tree_error(e.to_string()),
        }
    }
    pub(super) fn tree_error(&mut self, message: String) {
        self.tree.pending = None;
        self.tree.replacing = false;
        self.tree.notice = message.clone();
        if let Some(s) = self.tree_snapshot.as_mut() {
            std::sync::Arc::make_mut(s)["error"] = json!(message);
        }
        self.set_status_notice(message);
    }
    pub(super) fn receive_tree(&mut self, data: Value) {
        self.tree.pending = None;
        self.tree.replacing = false;
        if self.tree.session != *self.remote_session_id.as_ref().unwrap_or(&self.session.id) {
            return;
        }
        if data["tree"].is_object() {
            self.tree_snapshot = Some(std::sync::Arc::new(data["tree"].clone()));
            if self.tree.open {
                match serde_json::from_value(data["tree"].clone()) {
                    Ok(s) => self.tree.load(s, self.tree_number.take()),
                    Err(e) => self.tree_error(e.to_string()),
                }
            }
        }
        if let Some(e) = data["error"].as_str() {
            self.tree_error(e.into());
            return;
        }
        if data["changed"] == true {
            self.tree.open = false;
            if let Some(text) = data["refill"].as_str() {
                self.input = text.into();
                self.cursor_pos = self.input.len();
            }
            self.follow_chat_bottom();
        }
    }
    pub(super) fn paint_tree(&self, f: &mut Frame) {
        let t = &self.tree;
        if !t.open {
            return;
        }
        let a = f.area();
        let w = a.width.min(100);
        let h = a.height.min(36);
        let area = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        let accent = Style::default().fg(theme::accent_color());
        let bold = accent.add_modifier(Modifier::BOLD);
        let danger = Style::default().fg(theme::error_color());
        let card = Style::default().bg(theme::selection_bg_color());
        let active = card.patch(bold);
        let mut footer = vec![];
        let mut detail = vec![];
        let mut range = 0..0;
        if let Some(&i) = t.visible.get(t.selected) {
            let r = &t.rows[i];
            let branch = r.branch.is_some();
            let hint = if branch {
                "↵ 分支操作    o 只读预览"
            } else if r.entry.role == "summary" {
                "↵ 从此处继续    o 只读预览"
            } else if r.entry.role == "user" {
                "↵ 回溯并编辑    o 跳到聊天"
            } else {
                "↵ 从此处继续    o 跳到聊天"
            };
            if h >= 8 && matches!(t.mode, Mode::Browse | Mode::Preview) {
                let preview = t.mode == Mode::Preview;
                let limit = if preview {
                    h.saturating_sub(6) as usize
                } else {
                    2
                };
                let mut row = String::new();
                let mut width = 0;
                for c in r.entry.text.chars().filter(|&c| c != '\r') {
                    let cells = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    if c == '\n' || width + cells > w.saturating_sub(7) as usize {
                        if detail.len() + 1 == limit {
                            row.push('…');
                            break;
                        }
                        detail.push(Line::from(format!("   {row}")).style(card));
                        row.clear();
                        width = 0;
                        if c == '\n' {
                            continue;
                        }
                    }
                    width += cells;
                    row.push(c);
                }
                if !row.is_empty() {
                    detail.push(Line::from(format!("   {row}")).style(card));
                }
                if !preview {
                    detail.push(Line::styled(format!("   {hint}"), active));
                }
            }
            match t.mode {
                Mode::Choices(n) => {
                    let choices: &[&str] = if branch {
                        &["切换分支", "删除分支…"]
                    } else {
                        &["保留原分支", "摘要分支 · 带入摘要并保留原分支", "删除分支…"]
                    };
                    for (j, item) in choices.iter().enumerate() {
                        detail.push(Line::styled(
                            format!("{} {item}", if j == n { "\u{f043e}" } else { "\u{f0130}" }),
                            if j == n { active } else { card },
                        ));
                    }
                }
                Mode::Confirm(yes) => {
                    range = t.range(i);
                    let affected = &t.rows[range.clone()];
                    let branches = affected.iter().filter(|r| r.head).count();
                    detail.push(Line::styled(
                        format!(
                            "永久删除 {} 个事件，含 {} 条历史分支",
                            affected.len(),
                            branches
                        ),
                        card.patch(danger),
                    ));
                    for (label, row) in [("从", affected.first()), ("至", affected.last())] {
                        if let Some(row) = row {
                            detail.push(
                                Line::from(format!(
                                    "{label} {} · {}",
                                    row.entry.role,
                                    row.entry.text.replace('\n', " ")
                                ))
                                .style(card),
                            );
                        }
                    }
                    detail.push(Line::styled(
                        if yes {
                            "  取消    ▶ 永久删除"
                        } else {
                            "▶ 取消      永久删除"
                        },
                        card.patch(danger),
                    ));
                }
                _ => {}
            }
        }
        if !t.notice.is_empty() {
            footer.push(Line::styled(t.notice.clone(), danger));
        }
        footer.push(Line::from(match t.mode {
            Mode::Browse if w < 67 => "↑↓选 o跳转 ↵操作 /搜索 g当前 Esc退出".into(),
            Mode::Browse => {
                "↑↓ 选择  o 跳转/预览  ↵ 操作  ←→ 折叠  / 搜索  g 当前  Esc 关闭".into()
            }
            Mode::Preview => "只读预览    Esc 返回".into(),
            Mode::Search => format!("/ {}▏  Enter 定位  Esc 清除", t.query),
            Mode::Choices(_) => "↑↓ 选择  Enter 确认  Esc 返回 · 工作区文件保持原样".into(),
            Mode::Confirm(_) => "←→ 选择  Enter 确认  Esc 取消".into(),
        }));
        let available = (h as usize).saturating_sub(2 + footer.len());
        // Keep the selected event and the final confirmation visible on short screens.
        let excess = detail.len().saturating_sub(available.saturating_sub(1));
        detail.drain(..excess);
        let room = available.saturating_sub(detail.len());
        let start = t
            .selected
            .saturating_sub(room / 2)
            .min(t.visible.len().saturating_sub(room));
        let mut lines = vec![];
        for (pos, &i) in t.visible.iter().enumerate().skip(start).take(room) {
            let r = &t.rows[i];
            let e = &r.entry;
            let selected = pos == t.selected;
            let rail = if r.head {
                let arrow = if t.expanded.contains(r.branch.as_ref().unwrap()) {
                    "▾"
                } else {
                    "▸"
                };
                format!("{}╰─{arrow}", "  ".repeat((r.depth - 1).min(8)))
            } else if r.depth > 0 {
                let end = t.visible.get(pos + 1).is_none_or(|&j| {
                    let next = &t.rows[j];
                    next.depth < r.depth || (next.depth == r.depth && next.head)
                });
                format!(
                    "{}{}",
                    "  ".repeat((r.depth - 1).min(8)),
                    if end { "  ╰" } else { "  │" }
                )
            } else if e.current {
                "◉".into()
            } else if t.rows.get(i + 1).is_some_and(|next| next.head) {
                "┬".into()
            } else {
                match e.role.as_str() {
                    "user" => "●",
                    "assistant" => "○",
                    _ if e.is_error == Some(true) => "×",
                    _ if e.is_error == Some(false) => "✓",
                    _ => "·",
                }
                .into()
            };
            let (role, color) = match e.role.as_str() {
                "user" => ("你", theme::user_color()),
                "assistant" => ("助手", theme::ai_color()),
                "summary" => ("摘要", theme::info_color()),
                other => (other, theme::tool_color()),
            };
            let color = if e.is_error == Some(true) {
                theme::error_color()
            } else {
                color
            };
            let intent = e.intent.as_deref().filter(|s| !s.trim().is_empty());
            let label = if r.head {
                format!("历史分支 · {} 项  ", r.count)
            } else if e.current {
                "当前  ".into()
            } else {
                String::new()
            };
            let number = e.number.map(|n| format!("#{n}  ")).unwrap_or_default();
            let style = if range.contains(&i) {
                danger
            } else if selected {
                card
            } else {
                Style::default()
            };
            let text =
                if selected && matches!(t.mode, Mode::Browse | Mode::Preview) && !detail.is_empty()
                {
                    intent.unwrap_or_default().replace(['\r', '\n'], " ")
                } else {
                    intent.unwrap_or(&e.text).replace(['\r', '\n'], " ")
                };
            lines.push(
                Line::from(vec![
                    Span::styled(
                        format!("{rail} {label}"),
                        if e.is_error == Some(true) {
                            danger
                        } else if e.current || selected {
                            accent
                        } else {
                            Style::default().fg(theme::dim_color())
                        },
                    ),
                    Span::styled(format!("{role}  "), Style::default().fg(color)),
                    Span::styled(number, Style::default().fg(theme::dim_color())),
                    Span::raw(text),
                ])
                .style(style),
            );
            if selected {
                lines.append(&mut detail);
            }
        }
        if lines.is_empty() && room > 0 {
            lines.push(Line::from("暂无事件"));
        }
        lines.resize(
            (h as usize).saturating_sub(2 + footer.len()),
            Line::default(),
        );
        lines.extend(footer);
        f.render_widget(Clear, area);
        f.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(accent)
                    .title(format!(
                        " \u{f126} 会话树 · {} 项  {} ",
                        t.visible.len(),
                        t.query
                    )),
            ),
            area,
        );
    }
}

#[cfg(test)]
mod tree_key_tests {
    use super::*;

    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({
            "revision":"v1",
            "entries":[
                {"id":"first","role":"user","number":1,"text":"question","current":false},
                {"id":"latest","role":"assistant","text":"answer","current":true}
            ],
            "branches":[{"id":"fork","parent":"first","entries":[
                {"id":"old","role":"assistant","text":"previous","current":false},
                {"id":"tail","role":"tool","text":"output","intent":"读取路径","isError":true,"current":false}
            ]}]
        })).unwrap()
    }

    fn opened() -> Tree {
        let mut tree = Tree {
            open: true,
            session: "s".into(),
            ..Tree::default()
        };
        tree.load(snapshot(), None);
        tree
    }

    #[test]
    fn jump_closes_only_after_success_and_restores_target() {
        let mut tree = opened();
        tree.key(Key::Home);
        assert_eq!(
            tree.key(Key::Char('o')),
            Some(json!({"op":"jump","revision":"v1","id":"first","number":1}))
        );
        assert!(tree.open);
        tree.finish_jump();
        assert!(!tree.open);
        tree.open = true;
        tree.load(snapshot(), None);
        assert_eq!(tree.selected, 0);
        tree.finish_jump();
        tree.session = "other".into();
        tree.load(snapshot(), None);
        assert_eq!(tree.selected, 2);
        assert_eq!(tree.key(Key::Char('o')).unwrap()["id"], "latest");
    }

    #[test]
    fn preview_is_read_only_and_reopening_reveals_branch_target() {
        let mut tree = opened();
        tree.key(Key::Up);
        tree.key(Key::Right);
        tree.key(Key::Down);
        for key in [Key::Char('o'), Key::Enter, Key::Right, Key::Enter] {
            assert!(tree.key(key).is_none());
            assert!(tree.mode == Mode::Preview && tree.open);
        }
        tree.key(Key::Esc);
        assert!(tree.mode == Mode::Browse && tree.open);
        tree.key(Key::Esc);
        tree.open = true;
        tree.load(snapshot(), None);
        assert_eq!(tree.rows[tree.visible[tree.selected]].entry.id, "tail");
        tree.key(Key::Esc);
        tree.load(snapshot(), Some(1));
        assert_eq!(tree.selected, 0);
    }

    #[test]
    fn o_is_search_input_and_does_not_execute_menu_actions() {
        let mut tree = opened();
        tree.key(Key::Char('/'));
        assert!(tree.key(Key::Char('o')).is_none());
        assert_eq!(tree.query, "o");
        tree.key(Key::Char('u'));
        assert_eq!(tree.visible.len(), 2); // previous, output
        tree.key(Key::Char('t'));
        assert_eq!(tree.visible.len(), 1);
        let entry = &tree.rows[tree.visible[0]].entry;
        assert_eq!(entry.intent.as_deref(), Some("读取路径"));
        assert_eq!(entry.is_error, Some(true));
        tree.key(Key::Esc);
        tree.key(Key::Enter);
        assert!(tree.key(Key::Char('o')).is_none());
        assert!(tree.mode == Mode::Choices(0));
    }
}
