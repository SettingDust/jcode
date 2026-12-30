use super::App;
use crossterm::event::{KeyCode as Key, KeyModifiers};
use jcode_tui_style::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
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
    kind: Option<String>,
    #[serde(rename = "ownerId")]
    owner_id: Option<String>,
    group: Option<Group>,
    #[serde(default)]
    truncated: bool,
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
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Group {
    tools: usize,
    summaries: usize,
    failed: usize,
    contains_current: bool,
}

fn normalize_legacy(entries: &mut [Entry]) {
    if entries.iter().all(|e| e.kind.is_some()) {
        return;
    }
    let mut metadata: Vec<_> = entries
        .iter()
        .map(|e| json!({"id":e.id,"role":e.role,"current":e.current,"isError":e.is_error}))
        .collect();
    crate::session::Session::annotate_tree_entries(&mut metadata);
    for (e, mut meta) in entries.iter_mut().zip(metadata) {
        e.kind = meta["kind"].as_str().map(str::to_owned);
        e.owner_id = meta["ownerId"].as_str().map(str::to_owned);
        e.group = serde_json::from_value(meta["group"].take()).ok();
    }
}
#[derive(Default)]
struct Tools {
    failed: bool,
    summaries: usize,
    owner: Option<usize>,
    count: usize,
    current: bool,
    open: bool,
}
struct Row {
    tools: Tools,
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
const FILTERS: [&str; 4] = ["全部事件", "消息", "工具", "失败"];
impl Entry {
    fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or(&self.role)
    }
    fn tool(&self) -> bool {
        self.kind() == "tool"
    }
    fn label(&self) -> &str {
        match if self.tool() {
            self.role.as_str()
        } else {
            self.kind()
        } {
            "user" => "用户",
            "assistant" => "助手",
            "summary" => "摘要",
            "browser" => "◎ 浏览器",
            "bash" | "shell" | "terminal" => "❯ 终端",
            "read" => "▤ 读取",
            "write" => "✎ 写入",
            "edit" | "apply_patch" => "✎ 编辑",
            "grep" | "agentgrep" | "glob" => "⌕ 搜索",
            "webfetch" => "◎ 网页",
            "websearch" => "◎ 网搜",
            "codemode" => "◇ 代码",
            "swarm" => "◇ 协作",
            "timeline" => "◇ 任务",
            "batch" => "◇ 批量",
            "tool" => "◇ 工具",
            other => other,
        }
    }
}
fn plain(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|s| !s.starts_with("```"))
        .map(|s| {
            let s = s
                .trim_start_matches("# ")
                .trim_start_matches("## ")
                .trim_start_matches("### ");
            s.strip_prefix("- ")
                .or_else(|| s.strip_prefix("> "))
                .unwrap_or(s)
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
fn aligned(
    mut line: Line<'static>,
    body: &str,
    style: Style,
    status: &str,
    right: Style,
    width: usize,
) -> Line<'static> {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let free = width.saturating_sub(line.width() + status.width());
    let mut used = 1;
    let mut text = body
        .chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= free
        })
        .collect::<String>();
    if text.len() < body.len() && free > 0 {
        text.push('…');
    }
    let pad = free.saturating_sub(text.width());
    line.spans.push(Span::styled(text, style));
    line.spans
        .push(Span::styled(format!("{}{status}", " ".repeat(pad)), right));
    line
}
#[derive(Default, PartialEq)]
enum ListState {
    #[default]
    Ready,
    Loading,
    Failed,
}

#[derive(Default)]
pub(super) struct Tree {
    list_state: ListState,
    open: bool,
    revision: String,
    rows: Vec<Row>,
    visible: Vec<usize>,
    selected: usize,
    detail_open: bool,
    page: Value,
    pub(super) panel_detail: Value,
    scroll: usize,
    max_scroll: std::cell::Cell<usize>,
    expanded: HashSet<String>,
    filter: usize,
    query: String,
    search_origin: Option<(usize, usize, bool)>,
    mode: Mode,
    notice: String,
    escape: Option<Instant>,
    pub(super) queued: Option<Value>,
    pub(super) receipt: Value,
    pub(super) pending: Option<u64>,
    pub(super) replacing: bool,
    session: String,
    pub(super) jump: super::tree_jump::Jump,
    bookmark: Option<(String, String, Option<String>)>,
}
impl Tree {
    fn load(&mut self, mut s: Snapshot, number: Option<usize>) {
        self.list_state = ListState::Ready;
        self.page = Value::Null;
        normalize_legacy(&mut s.entries);
        for branch in &mut s.branches {
            normalize_legacy(&mut branch.entries);
        }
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
                tools: Tools::default(),
                entry,
                branch: None,
                depth: 0,
                head: false,
                count: 0,
            })
            .collect();
        // Forks interrupt the display order but not the event sequence of their parent.
        let mut owners = HashMap::<String, usize>::new();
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
                        tools: Tools::default(),
                        entry,
                        branch: Some(b.id.clone()),
                        depth,
                        head: i == 0,
                        count,
                    });
                }
            }
            let Some(mut row) = stack.pop() else { break };
            if let Some(group) = row.entry.group.take() {
                owners.insert(row.entry.id.clone(), self.rows.len());
                row.tools.count = group.tools + group.summaries;
                row.tools.summaries = group.summaries;
                row.tools.failed = group.failed > 0;
                row.tools.current = group.contains_current && !row.entry.current;
            } else if let Some(id) = row.entry.owner_id.take() {
                row.tools.owner = owners.get(&id).copied();
            }
            parent = Some(row.entry.id.clone());
            depth = row.depth + 1;
            self.rows.push(row);
        }
        self.locate(number, number.is_some());
        if number.is_none()
            && let Some((session, id, branch)) = self.bookmark.take()
            && session == self.session
            && let Some(index) = self
                .rows
                .iter()
                .position(|r| r.entry.id == id && r.branch == branch)
        {
            if let Some(owner) = self.rows[index].tools.owner {
                self.rows[owner].tools.open = true;
            }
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
    fn locate(&mut self, number: Option<usize>, reveal: bool) {
        self.search_origin = None;
        self.detail_open = false;
        self.query.clear();
        self.filter = 0;
        if reveal
            && let Some(owner) = self
                .rows
                .iter()
                .find(|r| {
                    r.branch.is_none()
                        && number.map_or(r.entry.current, |n| r.entry.number == Some(n))
                })
                .and_then(|r| r.tools.owner)
        {
            self.rows[owner].tools.open = true;
        }
        self.rebuild();
        let pos = self.visible.iter().position(|&i| {
            let r = &self.rows[i];
            r.branch.is_none()
                && number.map_or(r.entry.current || (r.tools.current && !r.tools.open), |n| {
                    r.entry.number == Some(n)
                })
        });
        self.selected = pos.unwrap_or_else(|| self.visible.len().saturating_sub(1));
        if number.is_some() && pos.is_none() {
            self.notice = "未找到该消息编号".into();
        }
    }
    fn grouped(&self) -> bool {
        self.filter == 0 && self.query.is_empty() && self.mode != Mode::Search
    }
    fn rebuild(&mut self) {
        self.visible.clear();
        let mut hidden = usize::MAX;
        let q = self.query.to_lowercase();
        for (i, r) in self.rows.iter().enumerate() {
            if !self.grouped() {
                let e = &r.entry;
                if match self.filter {
                    1 => e.tool(),
                    2 => !e.tool(),
                    3 => e.is_error != Some(true),
                    _ => false,
                } {
                    continue;
                }
                if e.text.to_lowercase().contains(&q)
                    || e.label().contains(&q)
                    || e.intent
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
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
                if r.tools
                    .owner
                    .is_none_or(|owner| self.rows[owner].tools.open)
                {
                    self.visible.push(i);
                }
            }
        }
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }
    fn range(&self, index: usize) -> std::ops::Range<usize> {
        let r = &self.rows[index];
        if r.depth == 0 {
            // A sibling fork at the retained event is not part of the removed suffix.
            let start = if r.entry.kind() == "user" {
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
    // Use identical cell boundaries for scrolling and painting in both layouts.
    fn full_page<'a>(&'a self, entry: &'a Entry, width: usize, limit: usize) -> Vec<&'a str> {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let text = self.page["text"].as_str().unwrap_or(&entry.text);
        let mut rows = Vec::new();
        for line in text.lines() {
            let (mut start, mut cells) = (0, 0);
            for (pos, cluster) in line.grapheme_indices(true) {
                let n = cluster.width();
                if cells > 0 && cells + n > width {
                    rows.push(&line[start..pos]);
                    start = pos;
                    cells = 0;
                }
                cells += n;
            }
            rows.push(&line[start..]);
        }
        let max = rows.len().saturating_sub(limit);
        self.max_scroll.set(max);
        rows.drain(..self.scroll.min(max));
        rows.truncate(limit);
        rows
    }
    fn leave_search(&mut self) {
        self.mode = Mode::Browse;
        self.query.clear();
        if let Some((filter, selected, detail)) = self.search_origin.take() {
            self.filter = filter;
            self.selected = selected;
            self.detail_open = detail;
        }
        self.rebuild();
    }
    fn key(&mut self, key: Key) -> Option<Value> {
        if self.list_state != ListState::Ready {
            match key {
                Key::Esc => self.open = false,
                Key::Char('r') if self.list_state == ListState::Failed => {
                    return Some(json!({"op":"list","revision":"","id":""}));
                }
                _ => {}
            }
            return None;
        }
        self.notice.clear();
        if self.mode == Mode::Search {
            match key {
                Key::Esc => {
                    self.leave_search();
                    return None;
                }
                Key::Enter => {
                    if self.query.is_empty() {
                        self.leave_search();
                    } else if !self.visible.is_empty() {
                        self.mode = Mode::Browse;
                    }
                    return None;
                }
                Key::Up | Key::Down => {
                    self.selected = if key == Key::Up {
                        self.selected.saturating_sub(1)
                    } else {
                        (self.selected + 1).min(self.visible.len().saturating_sub(1))
                    };
                    return None;
                }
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
                self.leave_search();
            } else {
                self.finish_jump();
            }
            return None;
        }
        if self.mode == Mode::Browse {
            if key == Key::Char('/') {
                self.search_origin
                    .get_or_insert((self.filter, self.selected, self.detail_open));
            }
            if matches!(
                key,
                Key::Up | Key::Down | Key::Home | Key::End | Key::Char('j' | 'k' | 'n' | 'f' | '/')
            ) {
                self.detail_open = false;
            }
            match key {
                Key::Char('/') => {
                    self.filter = 0;
                    self.query.clear();
                    self.mode = Mode::Search;
                    self.selected = 0;
                    self.rebuild()
                }
                Key::Char('f') => {
                    self.filter = (self.filter + 1) % FILTERS.len();
                    self.selected = 0;
                    self.rebuild();
                }
                Key::Char('n') if !self.query.is_empty() => {
                    self.selected = (self.selected + 1) % self.visible.len().max(1)
                }
                Key::Char('g') => self.locate(None, true),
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
        if self.mode == Mode::Browse && key == Key::Char('t') && self.grouped() {
            let owner = r.tools.owner.unwrap_or(index);
            let row = &mut self.rows[owner];
            if row.tools.count > 0 {
                if row.head && self.expanded.insert(row.branch.clone().unwrap()) {
                    row.tools.open = true;
                } else {
                    row.tools.open = !row.tools.open;
                }
                if index != owner {
                    self.detail_open = false;
                }
                self.rebuild();
                self.selected = self
                    .visible
                    .iter()
                    .position(|&i| i == owner)
                    .unwrap_or(self.selected);
            }
            return None;
        }
        let request = |offset: u64| json!({"op":"detail","id":r.entry.id,"revision":self.revision,"offset":offset});
        let op = match (self.mode, key) {
            (Mode::Browse, Key::Char('v')) | (Mode::Browse, Key::Char('o'))
                if key == Key::Char('v') || branch || r.entry.kind() == "summary" =>
            {
                self.mode = Mode::Preview;
                self.scroll = 0;
                self.page = Value::Null;
                return r.entry.truncated.then(|| request(0));
            }
            (Mode::Preview, Key::Up | Key::Char('k')) => {
                self.scroll = self.scroll.saturating_sub(1);
                return None;
            }
            (Mode::Preview, Key::Down | Key::Char('j')) => {
                self.scroll = (self.scroll + 1).min(self.max_scroll.get());
                return None;
            }
            (Mode::Preview, Key::Right | Key::PageDown) => {
                return self.page["next"].as_u64().map(request);
            }
            (Mode::Preview, Key::Left | Key::PageUp) => {
                return self.page["offset"]
                    .as_u64()
                    .filter(|&n| n > 0)
                    .map(|n| request(n.saturating_sub(4096)));
            }
            (Mode::Preview, Key::Char('o')) => {
                self.mode = Mode::Browse;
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
            (Mode::Browse, Key::Char(' ') | Key::Left | Key::Right) => {
                self.detail_open = match key {
                    Key::Left => false,
                    Key::Right => true,
                    _ => !self.detail_open,
                };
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
                if self.tree.mode == Mode::Preview && self.tree.list_state == ListState::Ready {
                    self.tree.mode = Mode::Browse;
                } else {
                    self.tree.open = false;
                }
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
    pub(super) fn finish_tree_request(&mut self, error: Option<&str>) {
        let receipt = &mut self.tree.receipt;
        if receipt["state"] == "accepted" {
            receipt["state"] = json!(if error.is_some() { "error" } else { "done" });
            receipt["message"] = json!(error);
        }
    }

    pub(super) fn send_tree_command(&mut self, command: Value) {
        let panel_request = command["requestId"].as_str();
        let busy = self.tree.pending.is_some()
            || self.tree.queued.is_some()
            || self.tree.receipt["state"] == "accepted";
        if busy {
            if panel_request.is_some() {
                self.herdr_panels.get_mut().tree_rejection = json!({
                    "requestId":command["requestId"], "session":command["session"],
                    "state":"error", "message":"上一项操作尚未完成，请稍后重试"
                });
            } else if command["op"] != "list" {
                self.set_status_notice("上一项会话树操作尚未完成");
            }
            return;
        }
        if let Some(id) = panel_request {
            self.tree.receipt =
                json!({"requestId":id,"session":command["session"],"state":"accepted"});
        }
        if let Some(deadline) = command["expiresAt"].as_u64()
            && std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                >= deadline as u128
        {
            self.finish_tree_request(Some("操作已过期，请重新选择"));
            return;
        }
        if self.is_processing && command["op"] == "list" && command["session"].is_string() {
            self.finish_tree_request(Some("会话正忙，请稍后刷新"));
            return;
        }
        if command["op"] == "jump" {
            self.jump_to_tree_event(&command);
            return;
        }
        if self.is_processing && !matches!(command["op"].as_str(), Some("list" | "detail")) {
            self.tree_error("请等待当前回复结束".into());
            return;
        }
        self.tree.session = self
            .remote_session_id
            .as_ref()
            .unwrap_or(&self.session.id)
            .clone();
        if self.tree.open && command["op"] == "list" {
            self.tree.list_state = ListState::Loading;
        }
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
                            source_message_id: rendered.source_message_id,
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
        self.finish_tree_request(Some(&message));
        self.tree.pending = None;
        self.tree.replacing = false;
        if self.tree.list_state == ListState::Loading {
            self.tree.list_state = ListState::Failed;
        }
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
            self.tree.list_state = ListState::Ready;
            self.tree.open = false;
            self.finish_tree_request(Some("会话已切换"));
            return;
        }
        if self.tree.list_state == ListState::Loading {
            if let Some(error) = data["error"]
                .as_str()
                .or_else(|| data["tree"]["error"].as_str())
            {
                self.tree_error(error.into());
                return;
            }
            if !data["tree"].is_object() {
                self.tree_error("未收到会话树数据".into());
                return;
            }
            self.tree.list_state = ListState::Ready;
        }
        if data["detail"].is_object() {
            let mut page = data["detail"].clone();
            self.tree.notice.clear();
            if self.tree.receipt["state"] == "accepted" {
                page["session"] = json!(self.tree.session);
                page["requestId"] = self.tree.receipt["requestId"].clone();
                self.tree.panel_detail = page;
            } else if self.tree.open
                && self.tree.mode == Mode::Preview
                && page["revision"] == self.tree.revision
                && self
                    .tree
                    .visible
                    .get(self.tree.selected)
                    .is_some_and(|&i| page["id"] == self.tree.rows[i].entry.id)
            {
                self.tree.page = page;
                self.tree.scroll = 0;
            }
            self.finish_tree_request(None);
            return;
        }
        if data["tree"].is_object() {
            self.tree_snapshot = Some(std::sync::Arc::new(data["tree"].clone()));
            if self.tree.open {
                match serde_json::from_value(data["tree"].clone()) {
                    Ok(s) => self.tree.load(s, self.tree_number.take()),
                    Err(e) => {
                        self.tree.list_state = ListState::Failed;
                        self.tree_error(e.to_string());
                        return;
                    }
                }
            }
        }
        if let Some(e) = data["error"].as_str() {
            self.tree_error(e.into());
            return;
        }
        self.finish_tree_request(data["tree"]["error"].as_str());
        if data["changed"] == true {
            self.tree.open = false;
            if let Some(text) = data["refill"].as_str().filter(|text| !text.is_empty()) {
                // Check at receipt time, including edits made while the jump was pending.
                if self.input.is_empty()
                    && self.pending_images.is_empty()
                    && self.pasted_contents.is_empty()
                    && self.detached_images.is_empty()
                {
                    self.input = text.into();
                    self.cursor_pos = self.input.len();
                    self.reset_tab_completion();
                    self.sync_model_picker_preview_from_input();
                } else if self.stashed_input.is_none() {
                    self.stashed_input = Some(super::input::ComposerDraft::from_text(text));
                    self.set_status_notice("已保留输入，按 Ctrl+S 切换到回填内容");
                } else {
                    self.tree_refills
                        .push((self.tree.session.clone(), text.into()));
                    self.set_status_notice(
                        "已保留输入和暂存草稿，输入框为空时按 Ctrl+S 取回回填内容",
                    );
                }
            }
            self.follow_chat_bottom();
        }
    }
    pub(super) fn paint_tree(&self, f: &mut Frame) {
        let title = self
            .session
            .custom_title
            .as_deref()
            .or(self.session.title.as_deref());
        self.tree.paint(f, title);
    }
}
impl Tree {
    fn paint(&self, f: &mut Frame, session_title: Option<&str>) {
        let t = self;
        if !t.open {
            return;
        }
        let a = f.area();
        let split = a.width >= 108
            && a.height >= 14
            && matches!(t.mode, Mode::Search | Mode::Browse | Mode::Preview);
        let w = a.width.min(if split { 152 } else { 100 });
        let h = a.height.min(36);
        let area = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        let accent = Style::default().fg(theme::accent_color());
        let bold = accent.add_modifier(Modifier::BOLD);
        let danger = Style::default().fg(theme::error_color());
        let card = Style::default().bg(theme::selection_bg_color());
        let active = card.patch(bold);
        let dim = Style::default().fg(theme::dim_color());
        if t.list_state != ListState::Ready {
            let loading = t.list_state == ListState::Loading;
            let hint = if loading {
                "Esc 关闭"
            } else {
                "r 重试    Esc 关闭"
            };
            let panel = Rect::new(area.x + 1, area.y, w.saturating_sub(2), h);
            f.render_widget(Clear, area);
            f.render_widget(
                Paragraph::new(vec![
                    Line::styled("会话树", bold),
                    Line::styled("─".repeat(panel.width as usize), dim),
                    Line::styled(t.notice.as_str(), if loading { accent } else { danger }),
                ])
                .wrap(ratatui::widgets::Wrap { trim: false }),
                panel,
            );
            if h > 3 {
                f.render_widget(
                    Line::styled(hint, dim),
                    Rect::new(panel.x, panel.bottom() - 1, panel.width, 1),
                );
            }
            return;
        }
        let list_width = if split { w * 3 / 5 } else { w };
        let width = list_width.saturating_sub(2) as usize;
        let mut header = vec![];
        if h >= 10 {
            let title = session_title
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    t.rows
                        .iter()
                        .find(|r| r.branch.is_none() && r.entry.kind() == "user")
                        .map(|r| plain(&r.entry.text))
                        .unwrap_or_default()
                });
            let branches = 1 + t.rows.iter().filter(|r| r.head).count();
            header.push(aligned(
                Line::default(),
                "会话树",
                bold,
                "/ 搜索   f 筛选   Esc",
                dim,
                width,
            ));
            header.push(Line::styled("─".repeat(width), dim));
            header.push(aligned(
                Line::default(),
                title.lines().next().unwrap_or("未命名会话"),
                Style::default().add_modifier(Modifier::BOLD),
                &format!("{branches} 条分支"),
                dim,
                width,
            ));
            let total = if t.filter == 0 && t.query.is_empty() {
                t.rows.len()
            } else {
                t.visible.len()
            };
            header.push(aligned(
                Line::default(),
                FILTERS[t.filter],
                accent,
                &format!("{total} 个事件"),
                dim,
                width,
            ));
            header.push(Line::styled("─".repeat(width), dim));
            if h >= 12 && (t.mode == Mode::Search || !t.query.is_empty()) {
                use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
                let counter = if total == 0 {
                    "0 / 0".to_owned()
                } else {
                    format!("{} / {} ↑↓ ", t.selected + 1, total)
                };
                let cursor = if t.mode == Mode::Search { "▏" } else { "" };
                let mut room = width.saturating_sub(counter.width() + cursor.width() + 5);
                let mut start = t.query.len();
                for (offset, ch) in t.query.char_indices().rev() {
                    let Some(rest) = room.checked_sub(ch.width().unwrap_or(0)) else {
                        break;
                    };
                    room = rest;
                    start = offset;
                }
                let prefix = if start == 0 { " / " } else { " / …" };
                header.push(
                    aligned(
                        Line::default(),
                        &format!("{prefix}{}{cursor}", &t.query[start..]),
                        accent,
                        &counter,
                        dim,
                        width,
                    )
                    .style(card),
                );
            }
        }
        let header_height = header.len() as u16;
        let mut footer = vec![];
        let mut detail = vec![];
        let mut range = 0..0;
        if let Some(&i) = t.visible.get(t.selected) {
            let r = &t.rows[i];
            let branch = r.branch.is_some();
            let hint = if branch {
                "↵ 分支操作    o 只读预览"
            } else if r.entry.kind() == "summary" {
                "↵ 从此处继续    o 只读预览"
            } else if r.entry.kind() == "user" {
                "↵ 回溯并编辑    o 跳到聊天"
            } else {
                "↵ 从此处继续    o 跳到聊天"
            };
            let preview = t.mode == Mode::Preview && !split;
            if h >= 8
                && (preview || (matches!(t.mode, Mode::Browse | Mode::Preview) && t.detail_open))
            {
                if preview {
                    let limit = (h as usize).saturating_sub(header.len() + 3).max(1);
                    for row in t.full_page(&r.entry, list_width.saturating_sub(8) as usize, limit) {
                        detail.push(Line::from(format!("  │ {row}")).style(card));
                    }
                } else {
                    let limit = 2;
                    let mut row = String::new();
                    let mut width = 0;
                    let body = plain(&r.entry.text);
                    for c in body.chars().filter(|&c| c != '\r') {
                        let cells = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                        if c == '\n' || width + cells > list_width.saturating_sub(8) as usize {
                            if detail.len() + 1 == limit {
                                row.push('…');
                                break;
                            }
                            detail.push(Line::from(format!("  │ {row}")).style(card));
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
                        detail.push(Line::from(format!("  │ {row}")).style(card));
                    }
                    if r.entry.kind() == "user" && !branch {
                        detail.push(Line::styled(
                            "  │ 回溯后，这条消息会回填到输入框。",
                            card.patch(dim),
                        ));
                    }
                    detail.push(Line::styled(
                        format!("  │ {}", "─".repeat(list_width.saturating_sub(6) as usize)),
                        card.patch(dim),
                    ));
                    detail.push(Line::styled(format!("  │ {hint}   v 全文"), active));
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
        let reading = split && t.mode == Mode::Preview;
        if !t.notice.is_empty() && !reading {
            footer.push(Line::styled(t.notice.clone(), danger));
        }
        footer.push(Line::from(match t.mode {
            Mode::Browse if !t.query.is_empty() => "↑↓选 v全文 ↵操作 Esc 返回搜索前".into(),
            Mode::Browse if list_width < 67 => "↑↓选 空格正文 t工具 o跳转 ↵操作 g当前".into(),
            Mode::Browse => "↑↓选 空格正文 t工具 o跳转 ↵操作 ←→分支 /搜索 g当前 Esc".into(),
            Mode::Preview => format!(
                "↑↓滚动 {}{} Esc 返回",
                if t.page["offset"].as_u64().unwrap_or_default() > 0 {
                    "←上页 "
                } else {
                    ""
                },
                if t.page["next"].is_number() {
                    "→下页"
                } else {
                    ""
                }
            ),
            Mode::Search if h >= 12 && t.visible.is_empty() => "退格修改  Esc 返回搜索前".into(),
            Mode::Search if h >= 12 && t.query.is_empty() => "输入关键词  Esc 返回搜索前".into(),
            Mode::Search if h >= 12 => "↑↓选  Enter 定位  Esc 返回搜索前".into(),
            Mode::Search => format!("/ {}▏  Esc 返回", t.query),
            Mode::Choices(_) => "↑↓ 选择  Enter 确认  Esc 返回 · 工作区文件保持原样".into(),
            Mode::Confirm(_) => "←→ 选择  Enter 确认  Esc 取消".into(),
        }));
        let available = (h as usize).saturating_sub(header.len() + footer.len());
        // Keep the selected event and the final confirmation visible on short screens.
        let excess = detail.len().saturating_sub(available.saturating_sub(1));
        detail.drain(..excess);
        let room = available.saturating_sub(detail.len());
        let start = t
            .selected
            .saturating_sub(room / 2)
            .min(t.visible.len().saturating_sub(room));
        let mut lines = header;
        for (pos, &i) in t.visible.iter().enumerate().skip(start).take(room) {
            let r = &t.rows[i];
            let e = &r.entry;
            let selected = pos == t.selected;
            let tools_open =
                r.tools.open && (!r.head || t.expanded.contains(r.branch.as_ref().unwrap()));
            let current = e.current;
            let hidden_current = t.grouped() && !tools_open && r.tools.current;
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
            } else if hidden_current {
                "●".into()
            } else if current {
                "◉".into()
            } else {
                match e.kind() {
                    "user" => "●",
                    "assistant" => "○",
                    "summary" => "◇",
                    _ => "·",
                }
                .into()
            };
            let failed = e.is_error == Some(true);
            let expanded =
                selected && matches!(t.mode, Mode::Browse | Mode::Preview) && !detail.is_empty();
            let status = if failed && current {
                "× 当前"
            } else if current {
                "当前"
            } else if failed {
                "×"
            } else if e.is_error == Some(false) {
                "✓"
            } else {
                ""
            };
            let status = if t.grouped() && r.tools.count > 0 {
                let counts = match (r.tools.count - r.tools.summaries, r.tools.summaries) {
                    (0, n) => format!("{n} 条摘要"),
                    (n, 0) => format!("{n} 项工具"),
                    (n, m) => format!("{n} 项工具 · {m} 条摘要"),
                };
                format!(
                    "{} {counts}{}",
                    if tools_open { "▾" } else { "▸" },
                    if current { " 当前" } else { "" }
                )
            } else {
                status.to_owned()
            };
            let right = if failed || (t.grouped() && r.tools.failed) {
                danger
            } else if current {
                accent
            } else if r.tools.count > 0 {
                dim
            } else {
                Style::default().fg(theme::success_color())
            };
            let color = if failed || range.contains(&i) {
                danger
            } else if current {
                accent
            } else if e.tool() {
                dim
            } else {
                Style::default()
            };
            let mut prefix = vec![Span::styled(
                format!("{rail} "),
                if current || hidden_current {
                    accent
                } else if e.tool() {
                    dim
                } else {
                    Style::default()
                },
            )];
            if expanded {
                prefix.push(Span::styled("│ ", accent));
            }
            if r.head {
                prefix.push(Span::styled(format!("历史分支·{}项 ", r.count), accent));
            }
            prefix.push(Span::styled(
                format!("{:<4} ", e.label()),
                if expanded || current { accent } else { dim },
            ));
            if expanded && let Some(n) = e.number {
                prefix.push(Span::styled(format!("#{n} "), accent));
            }
            let text = match e.intent.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(s) => s.replace(['\r', '\n'], " "),
                None if expanded => String::new(),
                None => plain(&e.text).replace('\n', " "),
            };
            lines.push(
                aligned(Line::from(prefix), &text, color, &status, right, width).style(
                    if selected && (expanded || !current) {
                        card
                    } else {
                        Style::default()
                    },
                ),
            );
            if selected {
                lines.append(&mut detail);
            }
        }
        if t.visible.is_empty() && room > 0 {
            lines.push(Line::from(if t.query.is_empty() {
                "暂无事件"
            } else {
                "没有匹配，修改搜索或按 Esc 返回"
            }));
        }
        lines.resize((h as usize).saturating_sub(footer.len()), Line::default());
        lines.extend(footer);
        f.render_widget(Clear, area);
        if split && let Some(&index) = t.visible.get(t.selected) {
            let row = &t.rows[index];
            let entry = &row.entry;
            let x = area.x + list_width + 1;
            let pane = Rect::new(x, area.y, w - list_width - 2, h);
            let title = if row.branch.is_some() {
                "历史分支"
            } else {
                "当前分支"
            };
            let mut preview = vec![
                Line::styled(
                    format!("{} · {title}", if reading { "全文" } else { "只读预览" }),
                    bold,
                ),
                Line::styled("─".repeat(pane.width as usize), dim),
                Line::styled(entry.label().to_owned(), accent),
            ];
            if let Some(intent) = &entry.intent {
                preview.push(Line::from(intent.as_str()));
            }
            preview.resize(header_height as usize, Line::default());
            f.render_widget(
                Paragraph::new(preview),
                Rect {
                    height: header_height,
                    ..pane
                },
            );
            let body = Rect::new(x, pane.y + header_height, pane.width, h - header_height - 1);
            if reading {
                let lines: Vec<_> = t
                    .full_page(entry, body.width as usize, body.height as usize)
                    .into_iter()
                    .map(Line::from)
                    .collect();
                f.render_widget(Paragraph::new(lines), body);
            } else {
                f.render_widget(
                    Paragraph::new(entry.text.as_str())
                        .wrap(ratatui::widgets::Wrap { trim: false }),
                    body,
                );
            }
            let hint = if reading {
                if t.notice.is_empty() {
                    "Esc 返回只读预览"
                } else {
                    &t.notice
                }
            } else if t.mode == Mode::Search {
                if t.query.is_empty() {
                    "输入关键词预览匹配项"
                } else {
                    "Enter 定位后可查看全文"
                }
            } else {
                "v 查看全文    ↵ 操作"
            };
            f.render_widget(
                Line::styled(hint, dim),
                Rect::new(x, area.bottom() - 1, pane.width, 1),
            );
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x.saturating_add(1), area.y, width as u16, h),
        );
    }
}

#[cfg(test)]
mod interaction_tests;

#[cfg(test)]
mod tree_key_tests {
    use super::*;

    #[test]
    fn tree_detail_reads_pages_without_replacing_snapshot_or_draft() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = crate::tui::app::tests::create_test_app();
        app.session.replace_messages(Vec::new());
        app.session.add_message(
            crate::message::Role::User,
            vec![crate::message::ContentBlock::Text {
                text: format!("{}末尾", "文".repeat(4096)),
                cache_control: None,
            }],
        );
        app.input = "draft".to_string();
        app.tree.open = true;
        app.send_tree_command(json!({"op":"list"}));
        let before = app.tree_snapshot.clone().unwrap();
        assert!(app.tree.page.is_null());
        let cmd = app.tree.key(Key::Char('v')).unwrap();
        app.send_tree_command(cmd);
        assert_eq!(app.tree.page["next"], 4096);
        let mut term = Terminal::new(TestBackend::new(42, 24)).unwrap();
        term.draw(|frame| app.tree.paint(frame, None)).unwrap();
        app.tree.key(Key::Down);
        assert_eq!(app.tree.scroll, 1);
        let next = app.tree.key(Key::Right).unwrap();
        app.send_tree_command(next);
        assert_eq!(app.tree.page["text"], "末尾");
        assert_eq!(app.tree.key(Key::Left).unwrap()["offset"], 0);
        let mut panel = json!({"op":"detail","id":before["entries"][0]["id"],"revision":before["revision"],"session":before["session"],"requestId":"read-test"});
        app.send_tree_command(panel.clone());
        assert_eq!(app.tree.panel_detail["requestId"], "read-test");
        assert_eq!(app.tree.receipt["state"], "done");
        assert_eq!(app.tree.page["text"], "末尾");
        assert!(std::sync::Arc::ptr_eq(
            &before,
            app.tree_snapshot.as_ref().unwrap()
        ));
        panel["revision"] = json!("stale");
        panel["requestId"] = json!("expired");
        app.send_tree_command(panel);
        assert_eq!(app.tree.receipt["state"], "error");
        assert_eq!(app.input, "draft");
    }

    #[test]
    fn tree_refill_preserves_edits_and_stash_at_receipt() {
        let mut app = crate::tui::app::tests::create_test_app();
        app.tree.session = app
            .remote_session_id
            .clone()
            .unwrap_or_else(|| app.session.id.clone());
        app.input = "新输入 [image 1]".into();
        app.cursor_pos = "新".len();
        app.pending_images.push(("image/png".into(), "data".into()));
        app.pasted_contents.push("paste".into());
        app.receive_tree(json!({"changed":true,"refill":"原消息"}));
        app.receive_tree(json!({"changed":true,"refill":"第二条"}));
        assert_eq!(app.input, "新输入 [image 1]");
        app.toggle_input_stash();
        assert_eq!(app.input, "原消息");
        assert_eq!(app.cursor_pos, app.input.len());
        assert!(app.pending_images.is_empty() && app.pasted_contents.is_empty());
        app.toggle_input_stash();
        assert_eq!(app.input, "新输入 [image 1]");
        assert_eq!(app.cursor_pos, "新".len());
        assert_eq!(app.pending_images[0].1, "data");
        assert_eq!(app.pasted_contents, ["paste"]);
        app.input.clear();
        app.cursor_pos = 0;
        app.pending_images.clear();
        app.pasted_contents.clear();
        app.toggle_input_stash();
        assert_eq!(app.input, "第二条");
        assert_eq!(app.cursor_pos, app.input.len());
        app.toggle_input_stash();
        assert_eq!(app.input, "原消息");
    }

    #[test]
    fn tree_refill_preserves_attachment_only_input() {
        let mut app = crate::tui::app::tests::create_test_app();
        app.tree.session = app
            .remote_session_id
            .clone()
            .unwrap_or_else(|| app.session.id.clone());
        app.pending_images.push(("image/png".into(), "data".into()));
        app.receive_tree(json!({"changed":true,"refill":"回填"}));
        assert!(app.input.is_empty());
        app.toggle_input_stash();
        assert_eq!(app.input, "回填");
        assert!(app.pending_images.is_empty());
        app.toggle_input_stash();
        assert_eq!(app.input, "[image 1]");
        assert_eq!(app.pending_images[0].1, "data");
    }

    #[test]
    fn tree_42_columns() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut data = snapshot();
        data.entries[0].text = "## **支持 Floorp 浏览器**".into();
        data.entries[1].text = "**完成** `验证`".into();
        for (role, error) in [("terminal", false), ("browser", true)] {
            data.entries.insert(1,serde_json::from_value(json!({"id":role,"role":role,"text":"原始输出","intent":"打开临时测试页面并检查非常非常长的返回内容","isError":error,"current":false})).unwrap());
        }
        let mut tree = Tree {
            open: true,
            ..Tree::default()
        };
        tree.load(data, None);
        let mut terminal = Terminal::new(TestBackend::new(42, 24)).unwrap();
        terminal
            .draw(|frame| tree.paint(frame, Some("支持 Floorp 浏览器")))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let visible_rows = |buffer: &ratatui::buffer::Buffer| {
            (0..24u16)
                .map(|y| {
                    use unicode_width::UnicodeWidthStr;
                    let mut x = 0u16;
                    let mut row = String::new();
                    while x < 42 {
                        let symbol = buffer[(x, y)].symbol();
                        row.push_str(symbol);
                        x += symbol.width().max(1) as u16;
                    }
                    row
                })
                .collect::<Vec<_>>()
        };
        let folded = visible_rows(buffer);
        assert!(
            folded
                .iter()
                .any(|line| line.contains("用户") && line.contains("2 项工具")),
            "{folded:?}"
        );
        assert!(!folded.join("\n").contains("打开"));
        assert!(folded.join("\n").contains("t工具"));
        tree.key(Key::Home);
        tree.key(Key::Char('t'));
        tree.key(Key::End);
        terminal
            .draw(|frame| tree.paint(frame, Some("支持 Floorp 浏览器")))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows = visible_rows(buffer);
        let screen = rows.join("\n");
        if let Some(path) = std::env::var_os("JCODE_TREE_DUMP") {
            std::fs::write(path, &screen).unwrap();
        }
        assert!(
            screen.contains("6 个事件")
                && screen.contains("2 条分支")
                && screen.contains("支持 Floorp 浏览器"),
            "{screen}"
        );
        assert!(
            screen.contains("完成") && !screen.contains(['*', '`']),
            "{screen}"
        );
        for (label, status, fg) in [
            ("浏览器", "×", theme::error_color()),
            ("终端", "✓", theme::success_color()),
        ] {
            let y = rows
                .iter()
                .position(|row| row.contains(label) && row.contains("打开"))
                .unwrap() as u16;
            assert_eq!(buffer[(40, y)].symbol(), status, "{screen}");
            assert_eq!(buffer[(40, y)].fg, fg);
        }
        assert!(
            rows.iter().any(|row| row.contains("助手")
                && row.contains("完成 验证")
                && row.contains("当前")),
            "{screen}"
        );
        assert!(!screen.contains("从此处继续"));
        for (key, label) in [(Key::End, "从此处继续"), (Key::Home, "回溯并编辑")] {
            tree.key(key);
            for (press, expected) in [(false, false), (true, true), (true, false)] {
                if press {
                    tree.key(Key::Char(' '));
                }
                terminal.draw(|frame| tree.paint(frame, None)).unwrap();
                let rendered = visible_rows(terminal.backend().buffer()).join("\n");
                assert_eq!(rendered.contains(label), expected, "{label}: {rendered}");
            }
            tree.key(Key::Char('g'));
            assert!(!tree.detail_open);
        }
        tree.key(Key::Home);
        tree.key(Key::Char('t'));
        for expected in [3, 3, 2, 3] {
            tree.key(Key::Char('f'));
            assert_eq!(tree.visible.len(), expected);
        }
        tree.key(Key::Char('/'));
        tree.key(Key::Char('打'));
        assert_eq!(tree.visible.len(), 2);
        tree.key(Key::Enter);
        tree.key(Key::Char('n'));
        assert_eq!(tree.selected, 1);
        tree.key(Key::Char('g'));
        assert!(tree.rows[tree.visible[tree.selected]].entry.current);
    }
    #[test]
    fn current_tool_follows_fold_at_42_columns() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut data = snapshot();
        data.entries[1].current = false;
        data.entries.push(
            serde_json::from_value(
                json!({"id":"run","role":"terminal","text":"cargo test","current":true}),
            )
            .unwrap(),
        );
        let mut tree = Tree {
            open: true,
            ..Tree::default()
        };
        tree.load(data, None);
        let mut terminal = Terminal::new(TestBackend::new(42, 20)).unwrap();
        for (key, role, label) in [
            (None, "assistant", "助手"),
            (Some('g'), "terminal", "终端"),
            (Some('t'), "assistant", "助手"),
        ] {
            if let Some(key) = key {
                tree.key(Key::Char(key));
            }
            assert_eq!(tree.rows[tree.visible[tree.selected]].entry.role, role);
            terminal.draw(|frame| tree.paint(frame, None)).unwrap();
            let buffer = terminal.backend().buffer();
            let lines = (0..20u16)
                .map(|y| {
                    (0..42u16)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .replace(' ', "")
                })
                .collect::<Vec<_>>();
            assert!(
                lines.iter().any(|line| line.contains(label)
                    && if role == "assistant" {
                        line.contains('●') && !line.contains("当前")
                    } else {
                        line.contains("当前")
                    }),
                "{lines:?}"
            );
            assert_eq!(
                lines.iter().any(|line| line.contains("终端")),
                role == "terminal"
            );
        }
    }
    #[test]
    fn summaries_fold_with_tools_at_42_columns() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut data = snapshot();
        data.branches.clear();
        data.entries[1].current = false;
        let summary = |id: &str| {
            serde_json::from_value::<Entry>(
                json!({"id":id,"role":"summary","text":id,"current":id=="last"}),
            )
            .unwrap()
        };
        data.entries.insert(0, summary("first-summary"));
        data.entries.insert(2, summary("only"));
        data.entries.push(summary("last"));
        for n in 0..4 {
            data.entries.push(
                serde_json::from_value(
                    json!({"id":n.to_string(),"role":"read","text":"file","current":false}),
                )
                .unwrap(),
            );
        }
        let mut tree = Tree {
            open: true,
            ..Tree::default()
        };
        tree.load(data, None);
        assert_eq!(tree.visible, [0, 1, 3]);
        assert_eq!(tree.selected, 2);
        let mut terminal = Terminal::new(TestBackend::new(42, 20)).unwrap();
        terminal.draw(|frame| tree.paint(frame, None)).unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..20u16)
            .map(|y| {
                (0..42u16)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .replace(' ', "")
            })
            .collect::<Vec<_>>();
        assert!(
            lines.iter().any(|line| line.contains("●助手")
                && line.contains("4项工具·1条摘要")
                && !line.contains("当前")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("用户")
            && line.contains("1条摘要")
            && !line.contains("项工具")));
        tree.key(Key::Char('g'));
        assert_eq!(tree.rows[tree.visible[tree.selected]].entry.id, "last");
        tree.key(Key::Char('t'));
        tree.key(Key::Char('f'));
        assert_eq!(tree.visible.len(), 5);
        tree.key(Key::Char('/'));
        tree.key(Key::Char('摘'));
        assert_eq!(tree.visible.len(), 3);
    }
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

    pub(super) fn opened() -> Tree {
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
        tree.key(Key::Char('t'));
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
