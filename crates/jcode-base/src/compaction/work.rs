use super::reduction::{Outcome, outcome};
use super::*;

fn preview(text: &str, limit: usize) -> String {
    let prefix: String = text.chars().take(4096).collect();
    let safe = crate::message::redact_preview_secrets(&prefix);
    let line = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.len() > limit {
        format!("{}…", &line[..line.floor_char_boundary(limit - 3)])
    } else {
        line
    }
}

/// Newest first. Never replay tool payloads, result text or reasoning blocks.
pub(super) fn snapshot(messages: &[Message]) -> String {
    let mut task = String::new();
    let mut progress = String::new();
    let mut files = Vec::new();
    let mut tools = Vec::new();
    let mut results = HashMap::new();
    for message in messages.iter().rev().take(256) {
        for block in message.content.iter().rev().take(64) {
            match block {
                ContentBlock::Text { text, .. } => {
                    let text = text.trim_start();
                    if text.starts_with('<') || crate::message::legacy_display_role(text).is_some()
                    {
                        continue;
                    }
                    if message.role == Role::User && task.is_empty() {
                        task = preview(text, 320);
                    } else if message.role == Role::Assistant
                        && progress.is_empty()
                        && task.is_empty()
                    {
                        progress = preview(text, 320);
                    }
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    is_error,
                    content,
                } => {
                    results.insert(tool_use_id, (content.as_str(), *is_error));
                }
                ContentBlock::ToolUse {
                    id, name, input, ..
                } => {
                    let status = match results
                        .remove(id)
                        .map(|(body, error)| outcome(name, body, error))
                    {
                        Some(Outcome::Succeeded) => "ok",
                        Some(Outcome::Failed) => "error",
                        Some(Outcome::Unconfirmed) | None => "unconfirmed",
                    };
                    if tools.len() < 5 {
                        tools.push(format!("{}: {status}", preview(name, 40)));
                    }
                    if files.len() == 4 {
                        continue;
                    }
                    let mut record = |path: &str| {
                        let path = preview(path, 112);
                        if !path.is_empty() && files.len() < 4 {
                            files.push(format!("{name} {path}: {status}"));
                        }
                    };
                    match name.as_str() {
                        "edit" | "write" => {
                            if let Some(path) = input["file_path"].as_str() {
                                record(path);
                            }
                        }
                        "apply_patch" => {
                            if let Some(patch) = input["patch_text"].as_str() {
                                for line in patch
                                    [..patch.floor_char_boundary(patch.len().min(16384))]
                                    .lines()
                                {
                                    for prefix in [
                                        "*** Update File: ",
                                        "*** Add File: ",
                                        "*** Delete File: ",
                                        "*** Move to: ",
                                        "file ",
                                        "new ",
                                        "remove ",
                                        "move ",
                                    ] {
                                        if let Some(path) = line.strip_prefix(prefix) {
                                            record(path);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    let mut lines = Vec::new();
    for (label, value) in [
        ("Task", task),
        ("Progress", progress),
        ("File operations", files.join(", ")),
        ("Tools", tools.join(", ")),
    ] {
        if !value.is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("[W0 Recent work, newest first]\n{}", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_turn_is_bounded_and_redacted() {
        let text = snapshot(&[
            Message::user("obsolete"),
            Message::user("fix login token=private123"),
            Message::assistant_text(&"进度".repeat(500)),
        ]);
        assert!(text.contains("fix login") && text.contains("进度"));
        assert!(!text.contains("obsolete") && !text.contains("private123"));
        assert!(text.len() < 800);
    }

    #[test]
    fn reports_status_without_payloads() {
        let mut call = Message::assistant_text("");
        call.content = vec![
            ContentBlock::ReasoningTrace {
                text: "hidden".into(),
            },
            ContentBlock::ToolUse {
                id: "a".into(),
                name: "write".into(),
                input: serde_json::json!({"file_path":"src/lib.rs", "content":"hidden"}),
                thought_signature: Some("hidden".into()),
            },
        ]
        .into();
        assert!(snapshot(std::slice::from_ref(&call)).contains("unconfirmed"));
        let text = snapshot(&[call, Message::tool_result("a", "hidden", true)]);
        assert!(text.contains("write src/lib.rs: error"));
        assert!(!text.contains("hidden"));
    }
}
