use super::*;
use serde_json::{Value, json};
use std::sync::LazyLock;

const MASK: &str = "[REDACTED_SECRET]";

fn clip(text: &str, limit: usize) -> String {
    let half = limit / 2;
    let Some((head, _)) = text.char_indices().nth(half) else {
        return text.to_owned();
    };
    let tail = text.char_indices().rev().nth(half - 1).unwrap().0;
    if tail <= head {
        return text.to_owned();
    }
    format!("{}\n[truncated]\n{}", &text[..head], &text[tail..])
}

fn sensitive(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['-', '_', '.', ' '], "");
    [
        "password",
        "passwd",
        "token",
        "secret",
        "apikey",
        "privatekey",
        "accesskey",
        "credential",
        "cookie",
        "authorization",
        "passphrase",
        "sessionid",
    ]
    .iter()
    .any(|part| key.contains(part))
        || matches!(key.as_str(), "auth" | "pwd" | "key")
}

fn scrub(text: &str, limit: usize) -> String {
    // Drop the remainder of a sensitive command line, including quoted values
    // with whitespace, before taking either end of the evidence.
    static COMMAND: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"(?im)(?:--[\w.-]*(?:pass(?:word|wd|phrase)?|token|secret|key|auth|cookie|credential|user|pwd)[\w.-]*|(?:^|\s)-(?:u|b)|\b(?:mysql|docker login|sshpass)\b.*?\s-p|\bbearer)(?:[ \t=:]|$).*|\b[\w.-]*(?:password|passwd|pwd|token|secret|api[_-]?key|access[_-]?key|private[_-]?key|passphrase|auth(?:orization)?|cookie|credential)[\w.-]*["']?[ \t]*[:=].*"#
    ).unwrap()
    });
    let clean = COMMAND.replace_all(text, MASK);
    clip(&crate::message::redact_preview_secrets(&clean), limit)
}

fn sanitize(value: &Value, limit: usize, depth: usize) -> Value {
    if depth >= 16 {
        return json!("[truncated]");
    }
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, val) in map.iter().take(64) {
                let normalized = key.to_ascii_lowercase().replace(['_', '-'], "");
                if matches!(
                    normalized.as_str(),
                    "reasoning"
                        | "reasoningtrace"
                        | "thinking"
                        | "thoughtsignature"
                        | "encryptedcontent"
                ) {
                    continue;
                }
                let clean = if sensitive(key) {
                    json!(MASK)
                } else {
                    sanitize(val, limit, depth + 1)
                };
                out.insert(scrub(key, 256), clean);
            }
            if map.len() > 64 {
                out.insert("[truncated]".into(), json!(true));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            let mut mask_next = false;
            for item in items.iter().take(64) {
                out.push(if mask_next {
                    json!(MASK)
                } else {
                    sanitize(item, limit, depth + 1)
                });
                mask_next = item.as_str().is_some_and(|arg| {
                    matches!(arg, "-u" | "-p" | "-b" | "--user" | "--pass") || sensitive(arg)
                });
            }
            if items.len() > 64 {
                out.push(json!("[truncated]"));
            }
            Value::Array(out)
        }
        Value::String(text) => json!(clean_text(text, limit, depth + 1)),
        _ => value.clone(),
    }
}

fn clean_text(text: &str, limit: usize, depth: usize) -> String {
    if text.trim_start().starts_with(['{', '[']) {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            return clip(&sanitize(&value, limit, depth).to_string(), limit);
        }
    }
    scrub(text, limit)
}

// Input and receipt budgets in Unicode characters.
fn limits(name: &str) -> (usize, usize) {
    match name {
        "bash" | "shell" | "exec_command" => (4096, 8192),
        "edit" | "write" | "apply_patch" => (8192, 4096),
        "read" | "agentgrep" | "grep" => (2048, 6144),
        _ => (2048, 4096),
    }
}

pub(super) fn history(messages: &[Message]) -> Result<String> {
    let mut records = Vec::new();
    let mut calls = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        for block in &message.content {
            let data = match block {
                ContentBlock::Text { text, .. } => json!({"text": clean_text(text, 16384, 0)}),
                ContentBlock::ToolUse {
                    id, name, input, ..
                } => {
                    calls.insert(id, name.as_str());
                    let limit = limits(name).0;
                    let mut input = sanitize(input, limit, 0);
                    let encoded = input.to_string();
                    if encoded.chars().count() > limit + 128 {
                        input = json!(clip(&encoded, limit));
                    }
                    json!({"call": scrub(name, 256), "id": scrub(id, 256), "input": input})
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let name = calls.get(tool_use_id).copied().unwrap_or_default();
                    json!({"result_for": scrub(tool_use_id, 256), "error": is_error,
                        "receipt": clean_text(content, limits(name).1, 0)})
                }
                _ => continue,
            };
            records.push(
                json!({"record": index + 1, "role": format!("{:?}", message.role), "data": data}),
            );
        }
    }
    anyhow::ensure!(!records.is_empty(), "no visible history to summarize");
    Ok(serde_json::to_string(&records)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_calls_without_secrets_or_hidden_blocks() {
        let mut call = Message::tool_result("id", "", false);
        call.content = vec![
            ContentBlock::ReasoningTrace {
                text: "LEAK".into(),
            },
            ContentBlock::ToolUse {
                name: "bash".into(),
                id: "id".into(),
                thought_signature: Some("LEAK".into()),
                input: json!({"command":"deploy --password 'two words LEAK'", "nested":[{"apiKey":"LEAK"}], "argv":["run", "--token", "LEAK"]}),
            },
        ].into();
        let result = Message::tool_result(
            "id",
            r#"{"error":"failed","headers":{"Authorization":"LEAK"}}"#,
            true,
        );
        let raw = history(&[call, result]).unwrap();
        assert!(!raw.contains("LEAK"));
        let records: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(records[0]["data"]["call"], "bash");
        assert!(
            records[0]["data"]["input"]["command"]
                .as_str()
                .unwrap()
                .contains("deploy")
        );
        assert_eq!(records[1]["record"], 2);
        assert_eq!(records[1]["data"]["result_for"], "id");
        assert_eq!(records[1]["data"]["error"], true);
        assert!(raw.contains("failed"));
    }

    #[test]
    fn bounds_unicode_and_masks_before_clipping() {
        let text = format!("start{}end", "中".repeat(5000));
        let clipped = clean_text(&text, 4096, 0);
        assert!(clipped.starts_with("start") && clipped.ends_with("end"));
        assert!(clipped.contains("[truncated]") && clipped.chars().count() < 4150);
        assert!(!scrub(&format!("run --token={text}"), 256).contains("end"));
    }
}
