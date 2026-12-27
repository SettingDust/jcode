use crate::compaction::CompactionManager;
use crate::message::{ContentBlock, Role, legacy_display_role, redact_preview_secrets};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

fn arguments(name: &str, input: &Value) -> String {
    if name == "bash"
        && let Some(command) = input["command"].as_str()
    {
        return command.to_owned();
    }
    serde_json::to_string_pretty(input).unwrap_or_default()
}

pub(in crate::cli) fn run(
    id: &str,
    source: &str,
    label: &str,
    index: usize,
    offset: usize,
    range: Option<&str>,
) -> Result<()> {
    let mut session = super::local_context_session(id)?;
    let covered = session.compaction.as_ref().map_or(0, |s| s.compacted_count);
    let end = match range {
        Some(value) => {
            let (a, b) = value
                .split_once(':')
                .ok_or_else(|| anyhow::anyhow!("Invalid range"))?;
            ensure!(
                a.parse::<usize>()? == covered,
                "Compaction changed the context"
            );
            b.parse::<usize>()?
        }
        None => session.messages.len(),
    };
    ensure!(
        covered <= end && end <= session.messages.len(),
        "Context changed"
    );
    // Reapply published reductions, but never expose the synthetic summary prefix.
    let mut manager = CompactionManager::new();
    if let Some(state) = session.compaction.as_deref() {
        manager.restore_persisted_state(state, session.messages.len());
    }
    let view = manager.messages_for_api_with(session.provider_messages());
    let active = &view[view
        .len()
        .checked_sub(session.messages.len() - covered)
        .ok_or_else(|| anyhow::anyhow!("Context changed"))?..];
    let mut calls = HashMap::new();
    let mut entries = Vec::new();
    for (i, msg) in active.iter().take(end - covered).enumerate() {
        let stored = &session.messages[covered + i];
        for block in &msg.content {
            let matches = match block {
                ContentBlock::ToolUse {
                    id, name, input, ..
                } => {
                    calls.insert(id.as_str(), (name.as_str(), input));
                    source == "tools" && label == "Tool calls"
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    source == "results"
                        && calls.get(tool_use_id.as_str()).map_or("Other", |c| c.0) == label
                }
                ContentBlock::Text { text, .. } => {
                    source == "chat"
                        && label
                            == if msg.role == Role::User {
                                "User"
                            } else {
                                "Assistant"
                            }
                        && !stored.has_context_display_role()
                        && !text.trim().is_empty()
                        && !text.contains('\u{2063}')
                        && !text.trim_start().starts_with("<system-reminder>")
                        && !(msg.role == Role::User
                            && stored.display_role.is_none()
                            && legacy_display_role(text).is_some())
                }
                _ => false,
            };
            if matches {
                entries.push((covered + i + 1, block));
            }
        }
    }
    let count = entries.len();
    let mut result = json!({"count":count,"range":format!("{covered}:{end}")});
    if let Some((number, block)) = entries.into_iter().rev().nth(index) {
        let body = match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let command = calls
                    .get(tool_use_id.as_str())
                    .map(|(name, input)| arguments(name, input))
                    .unwrap_or_default();
                let input = if label == "bash" { "命令" } else { "参数" };
                let output = if *is_error == Some(true) {
                    "错误"
                } else {
                    "输出"
                };
                if command.is_empty() {
                    content.clone()
                } else {
                    format!("{input}\n{command}\n\n{output}\n{content}")
                }
            }
            ContentBlock::ToolUse { name, input, .. } => {
                format!("{name}\n{}", arguments(name, input))
            }
            ContentBlock::Text { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        let text = redact_preview_secrets(&body);
        ensure!(text.is_char_boundary(offset), "Invalid offset");
        let stop = text.floor_char_boundary(text.len().min(offset + 1200));
        result["message"] = json!(number);
        result["text"] = json!(&text[offset..stop]);
        result["next"] = json!((stop < text.len()).then_some(stop));
    }
    println!("{result}");
    Ok(())
}
