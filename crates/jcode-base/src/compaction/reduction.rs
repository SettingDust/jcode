use super::{ContentBlock, Message, evidence};
use crate::message::TOOL_OUTPUT_MISSING_TEXT;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

const AUTO_BYTES: usize = 4096;
const PREFIX: &str = "[Tool result reduced";

pub(super) use jcode_tool_types::ExecutionStatus as Outcome;

pub(super) fn outcome(name: &str, content: &str, is_error: Option<bool>) -> Outcome {
    if is_error == Some(true) {
        return Outcome::Failed;
    }
    // Legacy receipts have no confirmed success bit. Text can flag a possible
    // failure, but cannot certify a successful process exit.
    if jcode_tool_types::requires_execution_receipt(name) {
        if is_error == Some(false) {
            return Outcome::Succeeded;
        }
        static EXIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"(?i)\b(?:exit[ _-]?(?:code|status)|exited with code)"?\s*[:=]?\s*"?(-?[0-9]+)\b"#).unwrap()
        });
        if EXIT
            .captures_iter(content)
            .any(|m| m[1].parse::<i32>().is_ok_and(|code| code != 0))
        {
            return Outcome::Failed;
        }
        return Outcome::Unconfirmed;
    }
    if content.contains(TOOL_OUTPUT_MISSING_TEXT)
        || content.contains("run_in_background")
        || content.contains("running in background")
        || content.contains("pending approval")
        || content.contains("awaiting approval")
    {
        return Outcome::Unconfirmed;
    }
    Outcome::Succeeded
}

struct Receipt {
    call: (usize, usize),
    result: (usize, usize),
    tag: String,
    bytes: usize,
    saving: usize,
    automatic: bool,
}

fn placeholder(tag: &str) -> String {
    format!("{PREFIX}. Restore with conversation_search(tag=\"{tag}\")]")
}

fn tag(id: &str, body: &str) -> String {
    let digest = Sha256::new()
        .chain_update((id.len() as u64).to_be_bytes())
        .chain_update(id)
        .chain_update(body)
        .finalize();
    format!("§{}", &format!("{digest:x}")[..32])
}

// Positions are local to this snapshot. A detached tail and its source history
// must produce identical tags, even after earlier turns leave the request.
fn receipts(messages: &[Message]) -> Vec<Receipt> {
    let cutoff = jcode_compaction_core::hierarchical_ranges(messages, usize::MAX, 1)
        .last()
        .map_or(0, |range| range.end);
    let mut calls = HashMap::new();
    let mut results = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut signed = HashSet::new();
    for (i, message) in messages.iter().enumerate() {
        for (j, block) in message.content.iter().enumerate() {
            match block {
                ContentBlock::ToolUse {
                    id,
                    thought_signature,
                    ..
                } => {
                    if calls.insert(id, (i, j)).is_some() {
                        ambiguous.insert(id);
                    }
                    if thought_signature.is_some() {
                        signed.insert(i);
                    }
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    if !results.insert(tool_use_id) {
                        ambiguous.insert(tool_use_id);
                    }
                }
                _ => {}
            }
        }
    }
    let mut entries = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        for (j, block) in message.content.iter().enumerate() {
            let ContentBlock::ToolResult {
                tool_use_id: id,
                content,
                is_error,
            } = block
            else {
                continue;
            };
            let Some(&call) = calls.get(id) else { continue };
            if call >= (i, j)
                || id.is_empty()
                || ambiguous.contains(id)
                || content.is_empty()
                || content.starts_with(PREFIX)
                || content.contains(TOOL_OUTPUT_MISSING_TEXT)
                || content.contains(" chars truncated for context recovery]")
                || content.contains("[truncated]")
                || content.ends_with("... (output truncated)")
                || content.contains("[Tool output truncated by jcode:")
            {
                continue;
            }
            let ContentBlock::ToolUse { name, .. } = &messages[call.0].content[call.1] else {
                unreachable!()
            };
            let tag = tag(id, content);
            let bytes = content.len();
            let protected = i >= cutoff
                || signed.contains(&call.0)
                || outcome(name, content, *is_error) != Outcome::Succeeded
                || matches!(
                    name.as_str(),
                    "ask_user"
                        | "request_user_input"
                        | "send_message_to_user_async"
                        | "request_user_input_async"
                        | "permission"
                        | "approve"
                );
            let saving = if protected {
                0
            } else {
                bytes.saturating_sub(placeholder(&tag).len())
            };
            let automatic = jcode_tool_types::requires_execution_receipt(name)
                || matches!(
                    jcode_tool_types::resolve_tool_name(name),
                    "read"
                        | "agentgrep"
                        | "grep"
                        | "edit"
                        | "write"
                        | "apply_patch"
                        | "webfetch"
                        | "websearch"
                );
            entries.push(Receipt {
                call,
                result: (i, j),
                tag,
                bytes,
                saving,
                automatic,
            });
        }
    }
    entries
}

pub fn recoverable_tool_tags(messages: &[Message]) -> Vec<(String, usize)> {
    receipts(messages)
        .into_iter()
        .map(|r| (r.tag, r.saving))
        .collect()
}

pub(super) fn plan(messages: &[Message], _offset: usize, requested: &[String]) -> Vec<String> {
    select(messages, requested, |_| true)
}

pub(super) fn distant(messages: &[Message], window: usize) -> Vec<String> {
    use jcode_compaction_core::{CHARS_PER_TOKEN, content_char_count, hierarchical_ranges};

    let turn_cut = hierarchical_ranges(messages, usize::MAX, 3)
        .last()
        .map_or(0, |range| range.end);
    // The block crossing the threshold counts only for earlier receipts.
    // Repeated result IDs are already excluded as ambiguous by receipts().
    let mut token_cut = (0, 0);
    if window > 0 {
        let mut newer = 0usize;
        'suffix: for (i, message) in messages.iter().enumerate().rev() {
            for (j, block) in message.content.iter().enumerate().rev() {
                newer = newer.saturating_add(content_char_count(std::slice::from_ref(block)));
                if newer / CHARS_PER_TOKEN >= window.div_ceil(4) {
                    token_cut = (i, j);
                    break 'suffix;
                }
            }
        }
    }
    select(messages, &[], |r| {
        r.result.0 < turn_cut || r.result < token_cut
    })
}

fn select(
    messages: &[Message],
    requested: &[String],
    eligible: impl Fn(&Receipt) -> bool,
) -> Vec<String> {
    let requested: HashSet<_> = requested.iter().collect();
    receipts(messages)
        .into_iter()
        .filter(|r| {
            eligible(r)
                && r.saving > 0
                && if requested.is_empty() {
                    r.automatic && r.bytes >= AUTO_BYTES
                } else {
                    requested.contains(&r.tag)
                }
        })
        .map(|r| r.tag)
        .collect()
}

pub(super) fn apply(messages: &mut [Message], _offset: usize, tags: &[String]) -> usize {
    if tags.is_empty() {
        return 0;
    }
    let tags: HashSet<_> = tags.iter().collect();
    let mut saved = 0;
    for r in receipts(messages) {
        if r.saving == 0 || !tags.contains(&r.tag) {
            continue;
        }
        let (i, j) = r.result;
        if let ContentBlock::ToolResult { content, .. } = &mut messages[i].content[j] {
            *content = placeholder(&r.tag);
            saved += r.saving;
        }
    }
    saved
}

pub fn expand(messages: &[Message], tag: &str) -> Option<String> {
    let r = receipts(messages).into_iter().find(|r| r.tag == tag)?;
    let ContentBlock::ToolUse {
        id, name, input, ..
    } = &messages[r.call.0].content[r.call.1]
    else {
        return None;
    };
    let ContentBlock::ToolResult {
        content, is_error, ..
    } = &messages[r.result.0].content[r.result.1]
    else {
        return None;
    };
    let clean = |text: &str| evidence::clean_text(text, usize::MAX, 0);
    Some(serde_json::json!({"tag": tag, "call": clean(name), "id": clean(id), "input": evidence::sanitize(input, usize::MAX, 0), "error": is_error, "receipt": clean(content)}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str) -> ContentBlock {
        ContentBlock::ToolUse {
            id: id.into(),
            name: "read".into(),
            input: serde_json::json!({"path":"file.rs", "password":"LEAK"}),
            thought_signature: None,
        }
    }

    fn history(body: &str) -> Vec<Message> {
        let mut assistant = Message::assistant_text("");
        assistant.content = vec![call("a")].into();
        vec![
            Message::user("start"),
            assistant,
            Message::tool_result("a", body, false),
            Message::user("next"),
        ]
    }

    #[test]
    fn distance_counts_authored_turns_and_preserves_auto_rules() {
        let mut source = history(&"x".repeat(AUTO_BYTES));
        source.push(Message::user("<system-reminder>notice</system-reminder>"));
        source.push(Message::user("second"));
        assert!(distant(&source, 0).is_empty());
        source.push(Message::user("third"));
        let tags = plan(&source, 0, &[]);
        assert_eq!(tags.len(), 1);
        assert_eq!(distant(&source, 0), tags);
        assert_eq!(distant(&source, usize::MAX), tags);
        source[2] = Message::tool_result("a", &"small".repeat(500), false);
        assert!(distant(&source, 4).is_empty());
    }

    #[test]
    fn distance_uses_only_blocks_after_each_receipt() {
        let body = "x".repeat(AUTO_BYTES);
        let mut source = history(&body);
        let tags = plan(&source, 0, &[]);
        // The only newer text is "next", exactly one estimated token.
        assert_eq!(distant(&source, 4), tags);
        assert!(distant(&source, 5).is_empty());
        source[1].content = vec![call("a"), call("b")].into();
        let second = Message::tool_result("b", &body, false);
        source[2].content = vec![source[2].content[0].clone(), second.content[0].clone()].into();
        assert_eq!(distant(&source, 4096), tags);
        assert!(distant(&source[..3], 4).is_empty());
        source[1].content = vec![call("a"), call("b"), call("pending")].into();
        assert!(distant(&source, 4).is_empty());
        source[1].content = vec![call("a")].into();
        source[2] = Message::tool_result("a", &body, true);
        assert!(distant(&source, 4).is_empty());
    }

    #[test]
    fn adaptive_receipts_restore_without_changing_continuation() {
        let body = "原始内容".repeat(2000);
        let history = history(&body);
        let mut manager = super::super::CompactionManager::new();
        manager.compaction_config.adaptive.cache_aware = false;
        let tags = plan(&history, 0, &[]);
        assert_eq!(manager.queue_reduction(tags.clone()), 1);
        manager.begin_cache_pass(&history);
        manager.reclaim_local(&history);
        let state = manager.persisted_state().unwrap();
        assert_eq!(state.compacted_count, 0);
        manager.restore_persisted_state(&state, history.len());
        assert!(
            expand(&manager.messages_for_continuation_with(&history), &tags[0])
                .unwrap()
                .contains(&body)
        );
        let api = manager.messages_for_api_with(&history);
        assert!(
            matches!(&api[2].content[0],ContentBlock::ToolResult{content,..} if content.starts_with(PREFIX))
        );
    }
    #[test]
    fn stable_tag_restores_scrubbed_source_only() {
        let body = format!("{}\nAuthorization: Bearer LEAK\nend", "中".repeat(10000));
        let source = history(&body);
        let tags = plan(&source, 0, &[]);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags, plan(&source, 97, &[]));
        let restored = expand(&source, &tags[0]).unwrap();
        assert!(restored.contains("file.rs") && restored.contains("end"));
        assert!(!restored.contains("LEAK"));
        assert!(expand(&history("changed"), &tags[0]).is_none());
        assert!(expand(&source[2..], &tags[0]).is_none());
    }

    #[test]
    fn explicit_reduction_preserves_protocol_and_counts_unicode_once() {
        let source = history(&"字".repeat(500));
        assert!(plan(&source, 0, &[]).is_empty());
        let (tag, saving) = recoverable_tool_tags(&source).pop().unwrap();
        let tags = plan(&source, 0, &[tag.clone(), tag.clone()]);
        assert_eq!(tags.len(), 1);
        let mut request = source.clone();
        assert_eq!(apply(&mut request, 20, &tags), saving);
        let ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } = &request[2].content[0]
        else {
            panic!()
        };
        assert_eq!(tool_use_id, "a");
        assert_eq!(*is_error, None);
        assert_eq!(saving, "字".repeat(500).len() - content.len());
        let budget = |messages: &[Message]| {
            messages
                .iter()
                .map(|m| jcode_compaction_core::content_char_count(&m.content))
                .sum::<usize>()
        };
        assert_eq!(budget(&source) - budget(&request), saving);
        assert!(content.contains(&tag));
        assert_eq!(apply(&mut request, 0, &tags), 0);
        assert!(expand(&request, &tag).is_none());
        assert!(expand(&source, &tag).is_some());
    }

    #[test]
    fn rejects_current_failed_signed_and_pending_groups() {
        let body = "x".repeat(AUTO_BYTES);
        let mut source = history(&body);
        let tags = plan(&source, 0, &[]);
        assert_eq!(tags.len(), 1);
        assert_eq!(apply(&mut source[..3], 0, &tags), 0);
        source[1].content = vec![call("a"), call("pending")].into();
        assert_eq!(apply(&mut source, 0, &tags), 0);
        let mut signed = call("a");
        if let ContentBlock::ToolUse {
            thought_signature, ..
        } = &mut signed
        {
            *thought_signature = Some("signature".into());
        }
        source[1].content = vec![signed].into();
        assert!(plan(&source, 0, &tags).is_empty());
        source[1].content = vec![call("a")].into();
        source[2] = Message::tool_result("a", &body, true);
        assert!(plan(&source, 0, &tags).is_empty());
    }

    #[test]
    fn missing_truncated_and_ambiguous_sources_are_unavailable() {
        for body in [TOOL_OUTPUT_MISSING_TEXT, "head\n[truncated]\ntail"] {
            assert!(recoverable_tool_tags(&history(body)).is_empty());
        }
        let mut duplicate = history("one");
        duplicate.push(Message::tool_result("a", "two", false));
        assert!(recoverable_tool_tags(&duplicate).is_empty());
    }

    #[test]
    fn automatic_threshold_uses_utf8_bytes() {
        let source = history(&"🙂".repeat(AUTO_BYTES / 4));
        assert_eq!(plan(&source, 0, &[]).len(), 1);
    }

    #[test]
    fn execution_status_protects_explicit_and_automatic_reduction() {
        for (name, suffix, status) in [
            ("bash", "Exit code: 0\nExit code: 7", "error"),
            ("exec_command", "Process exited with code 101", "error"),
            (
                "shell",
                "Command terminated without an exit code.",
                "unconfirmed",
            ),
            ("bash", "Exit code: 0", "unconfirmed"),
            ("bash", "", "unconfirmed"),
            ("bg", r#"{"exit_code":9}"#, "error"),
        ] {
            let body = format!("{}\n{suffix}", "x".repeat(AUTO_BYTES));
            let mut source = history(&body);
            let mut tool = call("a");
            if let ContentBlock::ToolUse {
                name: tool_name, ..
            } = &mut tool
            {
                *tool_name = name.into();
            }
            source[1].content = vec![tool].into();
            let (tag, saving) = recoverable_tool_tags(&source).pop().unwrap();
            assert_eq!(saving, 0);
            assert!(plan(&source, 0, &[]).is_empty());
            assert!(plan(&source, 0, std::slice::from_ref(&tag)).is_empty());
            assert_eq!(apply(&mut source, 0, std::slice::from_ref(&tag)), 0);
            assert!(expand(&source, &tag).is_some());
            assert!(super::super::work::snapshot(&source).contains(&format!("{name}: {status}")));
        }
    }
}
