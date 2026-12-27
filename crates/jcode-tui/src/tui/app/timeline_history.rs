use crate::tui::ui::{prepare::tool_fold, tools_ui};
use jcode_tui_messages::DisplayMessage;
use std::cell::RefCell;
use std::collections::{VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

const LIMIT: usize = 24;
type Rows = Vec<(String, String)>;

thread_local! {
    static CACHE: RefCell<Option<(u64, Rows)>> = const { RefCell::new(None) };
}

pub(super) fn fingerprint(app: &super::App) -> u64 {
    let mut hash = DefaultHasher::new();
    app.session.id.hash(&mut hash);
    app.active_client_session_id().hash(&mut hash);
    app.session
        .compaction
        .as_ref()
        .map(std::sync::Arc::as_ptr)
        .hash(&mut hash);
    app.timeline.expanded.hash(&mut hash);
    app.display_messages_version.hash(&mut hash);
    app.display_messages.len().hash(&mut hash);
    app.is_processing.hash(&mut hash);
    hash.finish()
}

pub(super) fn entries(app: &super::App) -> Vec<(String, String)> {
    let key = fingerprint(app);
    CACHE.with(|cache| {
        if let Some((old, rows)) = cache.borrow().as_ref()
            && *old == key
        {
            return rows.clone();
        }
        let rows = collect(&app.display_messages, app.is_processing);
        cache.replace(Some((key, rows.clone())));
        rows
    })
}

// Read only the short, public-facing digest layers. Never show the raw prompt,
// provider compaction blobs, reasoning, or the internal task/constraint ledger.
#[derive(serde::Deserialize)]
struct Index {
    version: u8,
    covered: usize,
    tree: Tree,
}
#[derive(serde::Deserialize)]
struct Tree {
    roots: Vec<String>,
    nodes: std::collections::HashMap<String, Block>,
}
#[derive(serde::Deserialize)]
struct Block {
    start: usize,
    end: usize,
    layers: [String; 4],
}

fn parse_blocks(json: &str, covered: usize) -> Vec<Block> {
    let Ok(mut index) = serde_json::from_str::<Index>(json) else {
        return vec![];
    };
    if index.version != 2 || index.covered != covered {
        return vec![];
    }
    let mut blocks = vec![];
    let mut cursor = covered;
    for id in index.tree.roots.iter().rev().take(LIMIT) {
        let Some(block) = index.tree.nodes.remove(id) else {
            return vec![];
        };
        if block.end != cursor || block.start >= block.end {
            return vec![];
        }
        cursor = block.start;
        blocks.push(block);
    }
    blocks.reverse();
    blocks
}

type DigestCache = (
    std::sync::Weak<crate::session::StoredCompactionState>,
    Vec<Block>,
);
thread_local! {static DIGESTS:RefCell<Option<DigestCache>>=const {RefCell::new(None)};}

pub(super) fn summaries(app: &super::App) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    if app.active_client_session_id() != Some(app.session.id.as_str()) {
        return out;
    }
    let Some(state) = &app.session.compaction else {
        return out;
    };
    let Some(json) = state.hierarchy.as_deref() else {
        return out;
    };
    DIGESTS.with(|cache| {
        let mut cached = cache.borrow_mut();
        let key = std::sync::Arc::downgrade(state);
        if !cached.as_ref().is_some_and(|(prev, _)| prev.ptr_eq(&key)) {
            *cached = Some((key, parse_blocks(json, state.compacted_count)));
        }
        let blocks = &cached.as_ref().unwrap().1;
        let expanded = app.timeline.expanded;
        for block in &blocks[if expanded {
            0
        } else {
            blocks.len().saturating_sub(3)
        }..]
        {
            let stamp = app
                .session
                .messages
                .get(block.end - 1)
                .and_then(|m| m.timestamp)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%H:%M  ")
                        .to_string()
                })
                .unwrap_or_default();
            let text = &block.layers[if expanded { 2 } else { 3 }];
            if let Some(line) = headline(text) {
                let _ = writeln!(out, "◆ {stamp}{line}");
            }
        }
    });
    out
}

fn headline(text: &str) -> Option<String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.contains(jcode_tui_markdown::REASONING_SENTINEL))?;
    let mut chars = line.chars().filter(|c| !c.is_control());
    let mut result: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    (!result.is_empty()).then(|| crate::message::redact_preview_secrets(&result))
}

fn collect(messages: &[DisplayMessage], processing: bool) -> Rows {
    // Keep references until the cutoff so old tool arguments never need formatting.
    let mut recent = VecDeque::with_capacity(LIMIT);
    let mut remember = |item| {
        if recent.len() == LIMIT {
            recent.pop_front();
        }
        recent.push_back(item);
    };
    // A plain spoken reply always breaks a fold. Leave one extra boundary for
    // a trailing reply that may still be streaming.
    let start = messages
        .iter()
        .enumerate()
        .rev()
        .take(512)
        .filter(|(_, m)| {
            m.role == "assistant"
                && !m.content.contains(jcode_tui_markdown::REASONING_SENTINEL)
                && headline(&m.content).is_some()
        })
        .nth(LIMIT + usize::from(processing))
        .map_or(messages.len().saturating_sub(512), |(i, _)| i + 1);
    let mut tail = &messages[start..];
    while !tail.is_empty() {
        let (run, rest) = tail.split_at(tool_fold::run_len(tail).max(1));
        tail = rest;
        let last = &run[run.len() - 1];
        let answer = last.role == "assistant" && headline(&last.content).is_some();
        // A final answer can share a fold with the tools preceding its marked reasoning.
        if processing && tail.is_empty() && !answer {
            break;
        }
        if run
            .iter()
            .any(|m| m.role == "tool" && m.tool_data.is_some())
        {
            remember((run, false));
        }
        if answer && !(processing && tail.is_empty()) {
            remember((run, true));
        }
    }
    recent
        .into_iter()
        .filter_map(|(run, answer)| {
            let text = if answer {
                headline(&run.last()?.content)?
            } else {
                let mut tools = run
                    .iter()
                    .filter(|m| m.role == "tool")
                    .filter_map(|m| m.tool_data.as_ref())
                    .filter(|t| tools_ui::canonical_tool_name(&t.name) != "todo");
                let first = tools.next()?;
                let more = tools.count();
                let suffix = if more == 0 {
                    String::new()
                } else {
                    format!(" +{more}")
                };
                let detail = if tools_ui::canonical_tool_name(&first.name) == "swarm"
                    && first.input["action"] == "spawn"
                {
                    first.intent.as_deref().unwrap_or("spawn").to_owned()
                } else {
                    tools_ui::get_tool_activity_detail(first)
                };
                headline(&format!("{}{suffix}  {detail}", first.name))?
            };
            // DisplayMessage carries durations but no wall-clock timestamp.
            Some((String::new(), text))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_reads_only_nonoverlapping_summary_roots() {
        let json = serde_json::json!({"version":2,"covered":4,"tree":{"roots":["n3","n4"],"nodes":{
            "n1":{"start":0,"end":1,"layers":["","","","child"]},
            "n3":{"start":0,"end":3,"layers":["","","long","first"]},
            "n4":{"start":3,"end":4,"layers":["","","detail","last"]}
        }}})
        .to_string();
        let blocks = parse_blocks(&json, 4);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].layers[3], "first");
        assert_eq!(blocks[1].layers[2], "detail");
        assert!(parse_blocks(&json, 3).is_empty());
        assert!(parse_blocks("bad", 4).is_empty());
    }

    #[test]
    fn keeps_recent_completed_answers_in_order() {
        let messages: Vec<_> = (0..27)
            .map(|i| DisplayMessage::assistant(format!("{i}\nbody")))
            .collect();
        let rows = collect(&messages, true);
        assert_eq!(rows.len(), 24);
        assert_eq!(rows[0].1, "2");
        assert_eq!(rows[23].1, "25");
    }

    #[test]
    fn hides_reasoning_and_raw_results() {
        let tool = DisplayMessage::tool(
            "private output",
            crate::message::ToolCall {
                id: "1".into(),
                name: "read".into(),
                input: serde_json::json!({"file_path":"a.rs"}),
                intent: Some("inspect".into()),
                thought_signature: None,
            },
        );
        let marked = jcode_tui_markdown::reasoning_line_markup("private reasoning");
        let messages = [
            DisplayMessage::reasoning("private"),
            tool,
            DisplayMessage::assistant(format!("{marked}\nDone")),
        ];
        assert!(collect(&messages[..2], true).is_empty());
        let rows = collect(&messages, false);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].1.starts_with("read"));
        assert!(!rows[0].1.contains("private"));
        assert_eq!(rows[1].1, "Done");
    }
}
