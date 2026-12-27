use super::{App, Arc, Duration, Instant, Value, json};
use crate::message::{ContentBlock, Role};
use crate::prompt::ContextInfo;
use crate::session::{Session, StoredCompactionState, StoredMessage};
use std::collections::HashMap;

type Version = (u64, u64, usize, u64);
pub(super) struct Projection {
    version: Version,
    info: ContextInfo,
    state: Option<Arc<StoredCompactionState>>,
}

fn ratio(read: Option<u64>, prompt: Option<u64>) -> Option<f64> {
    let (read, prompt) = (read?, prompt?);
    (prompt > 0 && read <= prompt).then(|| read as f64 / prompt as f64)
}

impl Projection {
    pub(super) fn capture(app: &App, session: &str, data: &mut Value) -> Self {
        let usage = &app.token_accounting;
        let (read, prompt) = app.session_cache_counts();
        data["context"] = json!({
            "session": session, "estimated": true,
            "cache": ratio(usage.last_cache_read_tokens, usage.last_cache_prompt_tokens),
            "sessionCache": ratio(read, prompt),
            "sources": [],
        });
        Self {
            version: (
                app.context_revision,
                app.display_messages_version,
                if app.is_remote {
                    app.display_messages.len()
                } else {
                    app.session.messages.len()
                },
                app.kv_cache.cache_generation,
            ),
            info: app.context_info.clone(),
            state: (app.session.id == session)
                .then(|| app.session.compaction.clone())
                .flatten(),
        }
    }
}

#[derive(Default)]
pub(super) struct Composition {
    session: String,
    version: Version,
    checked: Option<Instant>,
    sources: Value,
    retry: bool,
}

impl Composition {
    // Only the bounded publisher thread touches storage. Retain aggregates,
    // never the loaded transcript. Coalesce versions while streaming.
    pub(super) fn attach(&mut self, data: &mut Value, projection: Projection) {
        let context = &mut data["context"];
        let Some(session) = context["session"].as_str() else {
            return;
        };
        if self.session != session
            || self.checked.is_none()
            || ((self.retry || self.version != projection.version)
                && self
                    .checked
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(30)))
        {
            let stored = super::safe_id(session)
                .then(|| Session::load(session).ok())
                .flatten()
                .filter(|s| s.id == session);
            self.retry = stored.is_none()
                || stored
                    .as_ref()
                    .is_some_and(|s| s.messages.is_empty() && projection.version.2 > 0);
            let (messages, state) = match stored.as_ref() {
                Some(s) => (s.messages.as_slice(), s.compaction.as_deref()),
                None => (&[][..], projection.state.as_deref()),
            };
            self.sources = Value::Array(compose(projection.info, messages, state));
            self.session = session.to_owned();
            self.version = projection.version;
            self.checked = Some(Instant::now());
        }
        context["sources"] = self.sources.clone();
    }
}

fn compose(
    mut info: ContextInfo,
    messages: &[StoredMessage],
    state: Option<&StoredCompactionState>,
) -> Vec<Value> {
    let covered = state.map_or(0, |s| s.compacted_count);
    let mut prefix = vec![0usize];
    let mut names = HashMap::new();
    let mut results = HashMap::<&str, usize>::new();
    let mut counts = HashMap::<&str, usize>::new();
    info.user_messages_chars = 0;
    info.assistant_messages_chars = 0;
    info.tool_calls_chars = 0;
    info.session_context_chars = 0;
    for (i, msg) in messages.iter().enumerate() {
        let mut total = 0;
        for block in &msg.content {
            let size = crate::compaction::content_char_count(std::slice::from_ref(block));
            if let ContentBlock::ToolUse { id, name, .. } = block {
                names.insert(id.as_str(), name.as_str());
            }
            if i < covered {
                total += size;
                continue;
            }
            match block {
                ContentBlock::ToolUse { .. } | ContentBlock::ToolReference { .. } => {
                    info.tool_calls_chars += size
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    let name = names.get(tool_use_id.as_str()).copied().unwrap_or("Other");
                    *results.entry(name).or_default() += size;
                    *counts.entry(name).or_default() += 1;
                }
                ContentBlock::ProviderNative { .. } => *results.entry("Other").or_default() += size,
                ContentBlock::Text { text, .. }
                    if text.starts_with("<system-reminder>\n# Session Context") =>
                {
                    info.session_context_chars += size
                }
                _ if msg.role == Role::User => info.user_messages_chars += size,
                _ => info.assistant_messages_chars += size,
            }
        }
        if i < covered {
            prefix.push(prefix[i] + total);
        }
    }
    let mut grouped: Vec<_> = results.into_iter().collect();
    grouped.sort_unstable_by_key(|&(name, size)| (std::cmp::Reverse(size), name));
    let mut rows = sources(&info, &grouped);
    if let Some(items) = rows.iter_mut().find(|row| row["id"] == "results")
        .and_then(|row| row["items"].as_array_mut())
    {
        for item in items {
            if let Some(count) = item["label"].as_str().and_then(|name| counts.get(name)) {
                item["count"] = json!(count);
            }
        }
    }
    if let Some(source) = state.and_then(|s| summary(s, &prefix)) {
        rows.push(source);
    }
    rows
}

fn sources(c: &ContextInfo, results: &[(&str, usize)]) -> Vec<Value> {
    let mut out = vec![];
    let mut add = |id: &str, rows: &[(&str, usize)]| {
        let mut tokens = 0;
        let mut items = vec![];
        for &(label, bytes) in rows {
            if bytes == 0 {
                continue;
            }
            let n = bytes.div_ceil(4);
            tokens += n;
            items.push(json!({"label":label,"tokens":n}));
        }
        if tokens > 0 {
            out.push(json!({"id":id,"tokens":tokens,"items":items}));
        }
    };
    add("results", results);
    add(
        "chat",
        &[
            ("User", c.user_messages_chars),
            ("Assistant", c.assistant_messages_chars),
        ],
    );
    add(
        "tools",
        &[
            ("Tool definitions", c.tool_defs_chars),
            ("Tool calls", c.tool_calls_chars),
        ],
    );
    add(
        "files",
        &[
            ("AGENTS.md", c.project_agents_md_chars),
            ("~/AGENTS.md", c.global_agents_md_chars),
        ],
    );
    add(
        "system",
        &[
            ("System prompt", c.system_prompt_chars),
            ("Session", c.session_context_chars),
            ("Overlays", c.prompt_overlay_chars),
            ("Preferred tools", c.preferred_tools_chars),
            ("Skills", c.skills_chars),
            ("Self-dev", c.selfdev_chars),
            ("Memory", c.memory_chars),
        ],
    );
    out
}

#[derive(serde::Deserialize)]
struct Index {
    version: u8,
    covered: usize,
    tree: Tree,
}
#[derive(serde::Deserialize)]
struct Tree {
    tiers: HashMap<String, u8>,
    nodes: HashMap<String, Node>,
}
#[derive(serde::Deserialize)]
struct Node {
    start: usize,
    end: usize,
    layers: [String; 4],
}

fn summary(state: &StoredCompactionState, prefix: &[usize]) -> Option<Value> {
    let text = state.summary_text.trim();
    if state.openai_encrypted_content.is_some() || text.is_empty() {
        return None;
    }
    let end = state.compacted_count;
    let items = match state.hierarchy.as_deref() {
        Some(raw) if !raw.trim().is_empty() => blocks(raw, end, prefix).unwrap_or_default(),
        _ => {
            // Never export a structured working ledger as a legacy digest.
            let body = text
                .split("[W0]")
                .next()?
                .split("**[Emergency compaction]**")
                .next()?
                .trim_start_matches("[M0]")
                .trim();
            if body.is_empty() || body.contains(jcode_tui_markdown::REASONING_SENTINEL) {
                vec![]
            } else {
                vec![item(0, end, "Summary", body, prefix)]
            }
        }
    };
    Some(json!({"id":"summary","tokens":state.summary_text.len().div_ceil(4),"items":items}))
}

fn item(start: usize, end: usize, title: &str, text: &str, prefix: &[usize]) -> Value {
    let body = crate::message::redact_preview_secrets(text);
    let mut row = json!({
        "label": title, "title": title,
        "tokens": text.len().div_ceil(4),
        "body": &body[..body.floor_char_boundary(4096.min(body.len()))],
    });
    if start < end {
        row["label"] = json!(format!("{}–{}", start + 1, end));
        if let Some(&total) = prefix.get(end) {
            row["ref"] = json!(format!("{start}:{end}"));
            row["originalTokens"] = json!((total - prefix[start]).div_ceil(4));
        }
    }
    row
}

fn blocks(raw: &str, covered: usize, prefix: &[usize]) -> Option<Vec<Value>> {
    let index: Index = serde_json::from_str(raw).ok()?;
    if index.version != 2 || index.covered != covered {
        return None;
    }
    let mut rows = vec![];
    for (id, tier) in index.tree.tiers {
        if !(1..=4).contains(&tier) || !super::safe_id(&id) {
            continue;
        }
        let node = index.tree.nodes.get(&id)?;
        if node.start >= node.end || node.end > covered {
            return None;
        }
        let text = node.layers[usize::from(tier - 1)].trim();
        if text.is_empty() || text.contains(jcode_tui_markdown::REASONING_SENTINEL) {
            continue;
        }
        rows.push((node.start, node.end, id, tier, text));
    }
    rows.sort_unstable();
    // Adaptive nodes index the provider message vector, which Session builds
    // one-to-one from stored messages. Display one-based inclusive ranges,
    // retaining the zero-based half-open range for session excerpt.
    Some(
        rows.into_iter()
            .rev()
            .take(24)
            .rev()
            .map(|(start, end, id, tier, text)| {
                item(start, end, &format!("{id} · P{tier}"), text, prefix)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_cache_weights_history_and_live_prompts() {
        let mut app = App::new_for_remote(None);
        let context = |app: &App| {
            let mut data = json!({});
            Projection::capture(app, "test", &mut data);
            data["context"].take()
        };
        assert_eq!(context(&app)["sessionCache"], Value::Null);
        app.remote_token_usage_totals = Some(crate::protocol::TokenUsageTotals {
            cache_read_input_tokens: 70,
            cache_prompt_tokens: Some(80),
            ..Default::default()
        });
        app.token_accounting.total_cache_read_tokens = 10;
        app.token_accounting.total_cache_prompt_tokens = 20;
        app.token_accounting.last_cache_read_tokens = Some(10);
        app.token_accounting.last_cache_prompt_tokens = Some(20);
        let result = context(&app);
        assert_eq!(result["cache"], 0.5);
        assert_eq!(result["sessionCache"], 0.8);
        app.token_accounting.cache_prompt_incomplete = true;
        assert_eq!(context(&app)["sessionCache"], Value::Null);
        app.token_accounting.cache_prompt_incomplete = false;
        app.remote_token_usage_totals
            .as_mut()
            .unwrap()
            .cache_prompt_tokens = None;
        assert_eq!(context(&app)["sessionCache"], Value::Null);
    }

    #[test]
    fn legacy_summary_excludes_covered_results_and_groups_live_tools() {
        let stored = |role, block| StoredMessage {
            id: String::new(),
            role,
            content: vec![block].into(),
            display_role: None,
            timestamp: None,
            tool_duration_ms: None,
            token_usage: None,
        };
        let call = |id: &str, name: &str| {
            stored(
                Role::Assistant,
                ContentBlock::ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input: json!({}),
                    thought_signature: None,
                },
            )
        };
        let result = |id: &str| {
            stored(
                Role::User,
                ContentBlock::ToolResult {
                    tool_use_id: id.into(),
                    content: "private result".into(),
                    is_error: None,
                },
            )
        };
        let messages = [
            call("a", "old"),
            result("a"),
            call("b", "bash"),
            result("b"),
            call("c", "bash"),
            result("c"),
            call("d", "batch"),
            result("d"),
        ];
        let state = StoredCompactionState {
            hierarchy: None,
            summary_text: "legacy digest".into(),
            openai_encrypted_content: None,
            covers_up_to_turn: 2,
            original_turn_count: 2,
            compacted_count: 2,
        };
        let rows = compose(ContextInfo::default(), &messages, Some(&state));
        let items = rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["label"], "bash");
        assert_eq!(items[1]["label"], "batch");
        assert_eq!(items[0]["tokens"], 17);
        assert_eq!(items[0]["count"], 2);
        let digest = &rows.last().unwrap()["items"][0];
        assert_eq!(digest["body"], "legacy digest");
        assert_eq!(digest["originalTokens"], 22);
        assert_eq!(digest["ref"], "0:2");
        assert!(!json!(rows).to_string().contains("private result"));
    }

    #[test]
    fn categories_distinguish_results_from_calls() {
        let info = crate::prompt::ContextInfo {
            tool_results_chars: 80,
            tool_calls_chars: 12,
            user_messages_chars: 8,
            assistant_messages_chars: 4,
            ..Default::default()
        };
        let rows = sources(&info, &[("bash", 80)]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["id"], "results");
        assert_eq!(rows[0]["tokens"], 20);
        assert_eq!(rows[1]["tokens"], 3);
        assert_eq!(rows[2]["id"], "tools");
        assert_eq!(rows[2]["tokens"], 3);
    }

    #[test]
    fn last_request_requires_measured_buckets() {
        assert_eq!(ratio(Some(2), Some(8)), Some(0.25));
        assert_eq!(ratio(Some(0), Some(8)), Some(0.0));
        assert_eq!(ratio(None, Some(8)), None);
        assert_eq!(ratio(Some(8), Some(0)), None);
        assert_eq!(ratio(Some(9), Some(8)), None);
    }
    #[test]
    fn projected_layer_has_exclusive_source_range() {
        let raw = json!({"version":2,"covered":6,"tree":{"tiers":{"n1":5,"n2":3},"nodes":{"n2":{"start":2,"end":6,"layers":["detail","long","摘要","short"]}}}}).to_string();
        let rows = blocks(&raw, 6, &[0, 4, 8, 12, 16, 20, 28]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["originalTokens"], 5);
        assert_eq!(rows[0]["body"], "摘要");
        assert_eq!(rows[0]["ref"], "2:6");
        assert_eq!(rows[0]["label"], "3–6");
        assert!(blocks(&raw, 5, &[]).is_none());
        assert!(blocks("{}", 6, &[]).is_none());
    }
}
