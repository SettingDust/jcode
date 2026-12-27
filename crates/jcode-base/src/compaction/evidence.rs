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
    static URL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://)(?:[^/\s?#@]+@)?([^\s?#<>"']+)(?:[?#][^\s<>"']*)?"#).unwrap()
    });
    let text = URL.replace_all(text, "${1}${2}");
    let clean = COMMAND.replace_all(&text, MASK);
    clip(&crate::message::redact_preview_secrets(&clean), limit)
}

pub(super) fn sanitize(value: &Value, limit: usize, depth: usize) -> Value {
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

pub(super) fn clean_text(text: &str, limit: usize, depth: usize) -> String {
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

fn arguments(name: &str, input: &Value) -> String {
    let fields: &[&str] = match name {
        "bash" | "shell" | "exec_command" => &["command", "cmd", "cwd", "workdir", "run_in_background"],
        "bg" => &["action", "task_id", "task_ids", "latest", "wait_mode"],
        "read" | "agentgrep" | "grep" => &["file_path", "file", "path", "start_line", "limit", "mode", "query", "glob", "terms"],
        "write" | "edit" => &["file_path", "path"],
        "webfetch" | "websearch" => &["url", "query"],
        "codemode" => &["intent"],
        "batch" => &[], // Actual child order is recorded in the receipt.
        "apply_patch" => {
            let patch = input["patch_text"].as_str().or_else(|| input["patch"].as_str()).unwrap_or_default();
            let paths = patch.lines().filter(|line| {
                ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "*** Move to: ",
                 "file ", "new ", "remove ", "move ", "+++ ", "--- "]
                    .iter().any(|prefix| line.starts_with(*prefix))
            }).take(12).collect::<Vec<_>>();
            return scrub(&paths.join(", "), 512);
        }
        _ => return clip(&sanitize(input, 384, 0).to_string(), 512),
    };
    let mut selected = json!({});
    for &key in fields {
        if let Some(value) = input.get(key) {
            selected[key] = sanitize(value, 512, 0);
        }
    }
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        selected["edits"] = json!(edits.len());
    }
    clip(&selected.to_string(), 768)
}

fn receipt(name: &str, content: &str, failed: bool) -> String {
    // Select evidence before clipping so long logs cannot bury the first failure.
    static SIGNAL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(error\b|error\[|failed\b|failure\b|fatal\b|panicked|denied|not found|no matches|timed out|caused by|blocked|truncated)").unwrap()
    });
    static SUMMARY: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)exit[ _-]?(code|status)|exited with code|^exit:|test result:|\d+ (passed|failed|skipped|matches|hits|insertions|deletions)|^(task|status|completed|progress)[: ]").unwrap()
    });
    if let Ok(value @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(content) {
        let clean = sanitize(&value, 512, 0);
        let rows = clean.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(&clean));
        let mut selected = Vec::new();
        for row in rows {
            let mut fields = json!({});
            for key in ["id", "task_id", "tool", "name", "status", "success", "exit_code", "error",
                "reason", "progress", "answer", "choice", "message", "title", "url", "count", "matches"] {
                if let Some(value) = row.get(key) {
                    fields[key] = value.clone();
                }
            }
            if fields != json!({}) {
                selected.push(fields);
            }
        }
        if !selected.is_empty() {
            return clip(&Value::Array(selected).to_string(), 1200);
        }
        return clip(&clean.to_string(), 512);
    }
    let clean = scrub(content, usize::MAX);
    let mut facts = Vec::new();
    let mut errors = Vec::new();
    let mut summaries = std::collections::VecDeque::new();
    for line in clean.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if matches!(name, "batch" | "codemode") && facts.len() < 24
            && (line.starts_with("--- [") || line.starts_with("Error:") || SUMMARY.is_match(line))
        {
            facts.push(line);
        } else if SUMMARY.is_match(line) {
            if summaries.len() == 4 {
                summaries.pop_front();
            }
            summaries.push_back(line);
        } else if errors.len() < 2 && SIGNAL.is_match(line) {
            errors.push(line);
        } else if facts.len() < 12 && match name {
            "webfetch" | "websearch" => line.contains("://") || line.starts_with("Title"),
            "todo" | "swarm" => line.contains("status") || line.contains("task_id"),
            _ => false,
        } {
            facts.push(line);
        }
    }
    facts.extend(errors);
    facts.extend(summaries);
    if facts.is_empty() {
        let limit = match name {
            "todo" | "swarm" | "ask_user" | "request_user_input" => 1024,
            "read" | "agentgrep" | "grep" | "edit" | "write" | "apply_patch" if !failed => 200,
            _ => 384,
        };
        return clip(clean.trim(), limit);
    }
    let facts = facts.into_iter().map(|line| clip(line, 240)).collect::<Vec<_>>();
    clip(&facts.join(" | "), 1200)
}

/// Historian message numbers are local to this slice. Emit receipts in arrival
/// order so parallel calls and their endpoints remain independently addressable.
pub(super) fn compact(messages: &[Message]) -> Result<String> {
    let mut calls = HashMap::new();
    let mut records = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let number = index + 1;
        for block in &message.content {
            let record = match block {
                ContentBlock::Text { text, .. } if !text.trim().is_empty() => {
                    let role = match message.role {
                        Role::User => "U",
                        Role::Assistant => "A",
                    };
                    format!("{role} m{number} {}", clean_text(text, 16384, 0))
                }
                ContentBlock::ToolUse { id, name, input, .. } => {
                    calls.insert(id, name.as_str());
                    format!("TC m{number} {} {} {}", scrub(id, 128), scrub(name, 128), arguments(name, input))
                }
                ContentBlock::ToolResult { tool_use_id, content, is_error } => {
                    let name = calls.remove(tool_use_id).unwrap_or("unknown");
                    let failed = is_error.unwrap_or(false);
                    let status = if failed { "error" } else { "returned" };
                    format!("TC m{number} {} {} → {status} {}", scrub(tool_use_id, 128), scrub(name, 128), receipt(name, content, failed))
                }
                _ => continue,
            };
            records.push(record.replace(['\r', '\n'], " "));
        }
    }
    anyhow::ensure!(!records.is_empty(), "no visible history to summarize");
    Ok(records.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_parallel_receipts_keep_message_numbers() {
        let mut call = Message::assistant_text("");
        call.content = vec![
            ContentBlock::ReasoningTrace { text: "LEAK".into() },
            ContentBlock::ToolUse {
                id: "a".into(), name: "bash".into(), thought_signature: Some("LEAK".into()),
                input: json!({"command":"deploy --token LEAK"}),
            },
            ContentBlock::ToolUse {
                id: "b".into(), name: "write".into(), thought_signature: None,
                input: json!({"file_path":"a.rs", "content":"LEAK"}),
            },
        ].into();
        let out = compact(&[
            Message::user("修复"), call, Message::tool_result("b", "applied", false),
            Message::tool_result("a", "Exit code: 7", true), Message::assistant_text("失败"),
        ]).unwrap();
        for part in ["U m1 修复", "TC m2 a bash", "TC m2 b write", "a.rs", "TC m3 b write",
                     "TC m4 a bash → error Exit code: 7", "A m5 失败"] {
            assert!(out.contains(part), "{part}");
        }
        assert!(!out.contains("LEAK"));
    }

    #[test]
    fn compact_long_log_keeps_middle_error() {
        let noise = "building\n".repeat(2000);
        let log = format!("{noise}error[E0133]: unsafe call\n{noise}2 failed\nExit code: 101");
        let out = receipt("bash", &log, true);
        assert!(out.contains("unsafe call") && out.contains("2 failed"));
        assert!(out.contains("Exit code: 101") && !out.contains("building"));
        assert!(!receipt("bash", "done", false).contains("exit"));
    }

    #[test]
    fn compact_bg_wait_keeps_task_failure() {
        let out = receipt("bg", r#"{"task_id":"t1","status":"failed","exit_code":9,"output":"LEAK"}"#, false);
        assert!(out.contains("t1") && out.contains("failed") && out.contains("\"exit_code\":9"));
        assert!(!out.contains("LEAK"));
    }

    #[test]
    fn compact_urls_and_patch_omit_private_data() {
        let url = "https://LEAK:LEAK@example.org/docs?sig=LEAK#LEAK";
        let out = arguments("webfetch", &json!({"url":url}));
        assert!(out.contains("https://example.org/docs") && !out.contains("LEAK"));
        let patch = json!({"patch_text":"*** Update File: a.rs\n+LEAK"});
        assert_eq!(arguments("apply_patch", &patch), "*** Update File: a.rs");
    }

    #[test]
    fn compact_batch_keeps_error_with_child() {
        let log = "--- [1] read ---\nError: denied\n--- [2] edit ---\nOK\nCompleted: 1 succeeded, 1 failed";
        let out = receipt("batch", log, false);
        assert!(out.contains("[1] read --- | Error: denied | --- [2] edit"));
        assert!(out.contains("1 failed"));
    }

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
