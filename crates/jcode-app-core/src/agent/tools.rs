use crate::message::{ContentBlock, ToolCall};
use crate::terminal_println as println;
use crate::tool::ToolOutput;

pub(super) fn live_tool_output(name: &str, output: &ToolOutput) -> String {
    if name == "codemode"
        && let Some(previews) = output
            .metadata
            .as_ref()
            .and_then(|m| m.get("codemode_previews"))
        && let Some((body, data)) = output.output.rsplit_once("\n[codemode calls] ")
        && let Ok(mut calls @ serde_json::Value::Object(_)) = serde_json::from_str(data)
    {
        calls["previews"] = previews.clone();
        return format!("{body}\n[codemode calls] {calls}");
    }
    output.output.clone()
}

pub(super) const MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY: usize = 512 * 1024;

pub(super) fn cap_tool_output_for_history(tool_name: &str, mut output: ToolOutput) -> ToolOutput {
    if output.output.chars().count() <= MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY {
        return output;
    }

    let original_chars = output.output.chars().count();
    let kept = crate::util::truncate_str(&output.output, MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY);
    output.output = format!(
        "{}\n\n[Tool output truncated by jcode: tool `{}` produced {} chars; kept first {} chars to protect the remote protocol, session history, and prompt cache. Redirect large logs to a file and read targeted sections.]",
        kept, tool_name, original_chars, MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY,
    );
    output
}

pub(super) fn cap_sdk_tool_content_for_history(tool_name: &str, content: String) -> String {
    if content.chars().count() <= MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY {
        return content;
    }
    let original_chars = content.chars().count();
    let kept = crate::util::truncate_str(&content, MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY);
    format!(
        "{}\n\n[Tool output truncated by jcode: tool `{}` produced {} chars; kept first {} chars to protect the remote protocol, session history, and prompt cache. Redirect large logs to a file and read targeted sections.]",
        kept, tool_name, original_chars, MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY,
    )
}

/// Build live media for the session. Each connection filters out videos unless
/// it opted in, since the same turn can have both terminal and mobile viewers.
///
/// This mirrors how `render_messages_and_media` derives media from persisted
/// session history (source = ToolResult), so live-streamed images match what a
/// later History reload would produce. `tool_name` and `tool_input` provide the
/// label fallback (e.g. the `read` tool's `file_path`); `tool_call_id` anchors
/// the image to its tool message in the transcript.
pub(super) fn tool_output_side_pane_images(
    tool_call_id: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
    output: &ToolOutput,
) -> Vec<jcode_session_types::RenderedImage> {
    if output.images.is_empty() {
        return Vec::new();
    }
    let fallback_label = tool_input
        .get("file_path")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut videos = crate::session::RenderedVideoBudget::default();
    output
        .images
        .iter()
        .filter(|img| {
            !img.media_type.starts_with("video/") || videos.accept(&img.media_type, &img.data)
        })
        .map(|img| jcode_session_types::RenderedImage {
            history_message_index: None,
            media_type: img.media_type.clone(),
            data: img.data.clone(),
            label: img
                .label
                .as_ref()
                .map(|label| label.trim().to_string())
                .filter(|label| !label.is_empty())
                .or_else(|| fallback_label.clone()),
            source: jcode_session_types::RenderedImageSource::ToolResult {
                tool_name: tool_name.to_string(),
            },
            anchor: Some(jcode_session_types::RenderedImageAnchor::ToolCall {
                id: tool_call_id.to_string(),
            }),
        })
        .collect()
}

/// Metadata key a tool sets to load deferred tool definitions into context.
/// Value: array of registry tool names (e.g. `mcp__github__create_issue`).
pub(crate) const TOOL_REFERENCES_METADATA_KEY: &str = "tool_references";

/// Tool names a tool output asks to load via provider-native tool references.
pub(crate) fn tool_output_references(output: &ToolOutput) -> Vec<String> {
    output
        .metadata
        .as_ref()
        .and_then(|meta| meta.get(TOOL_REFERENCES_METADATA_KEY))
        .and_then(|refs| refs.as_array())
        .map(|refs| {
            refs.iter()
                .filter_map(|name| name.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Build the same failed receipt for blocking, streaming and inline turns.
/// Keep completed batch siblings in the transcript, not in the outer error
/// that may travel back through a provider or be written to diagnostic logs.
pub fn tool_error_result(id: &str, error: &mut anyhow::Error) -> (String, Vec<ContentBlock>) {
    let message = format!("Error: {error}");
    let output = if let Some(mut partial) = error
        .downcast_mut::<crate::tool::remote_exec::UnknownToolOutcome>()
        .and_then(|e| e.take_partial())
    {
        partial.output = format!("{message}\n\n{}", partial.output);
        cap_tool_output_for_history("partial result", partial)
    } else {
        ToolOutput::new(message)
    };
    let text = output.output.clone();
    let blocks = receipt_blocks(id.into(), output, Some(true));
    (text, blocks)
}

pub(super) fn tool_output_to_content_blocks(
    tool_use_id: String,
    name: &str,
    output: ToolOutput,
) -> Vec<ContentBlock> {
    let is_error = if jcode_tool_types::requires_execution_receipt(name) {
        output.execution_status(name).is_error()
    } else {
        None
    };
    receipt_blocks(tool_use_id, output, is_error)
}

fn receipt_blocks(
    tool_use_id: String,
    output: ToolOutput,
    is_error: Option<bool>,
) -> Vec<ContentBlock> {
    let references = tool_output_references(&output);
    let mut blocks = vec![ContentBlock::ToolResult {
        tool_use_id: tool_use_id.clone(),
        content: output.output,
        is_error,
    }];
    for img in output.images {
        let attachment = ContentBlock::attachment(img.media_type, img.data);
        let is_video = matches!(attachment, ContentBlock::Video { .. });
        blocks.push(attachment);
        if is_video {
            continue;
        }
        if let Some(label) = img.label.filter(|label| !label.trim().is_empty()) {
            blocks.push(ContentBlock::Text {
                text: format!(
                    "[Attached image associated with the preceding tool result: {}]",
                    label
                ),
                cache_control: None,
            });
        }
    }
    // References come last so image folding (which expects an image right
    // after its tool_result) is unaffected. Providers without native deferred
    // loading ignore them; the result text still names the tools.
    blocks.extend(
        references
            .into_iter()
            .map(|tool_name| ContentBlock::ToolReference {
                tool_use_id: tool_use_id.clone(),
                tool_name,
            }),
    );
    blocks
}

pub(super) fn print_tool_summary(tool: &ToolCall) {
    match tool.name.as_str() {
        "bash" => {
            if let Some(cmd) = tool.input.get("command").and_then(|v| v.as_str()) {
                let short = if cmd.len() > 60 {
                    format!("{}...", crate::util::truncate_str(cmd, 60))
                } else {
                    cmd.to_string()
                };
                println!("$ {}", short);
            }
        }
        "read" | "write" | "edit" => {
            if let Some(path) = tool.input.get("file_path").and_then(|v| v.as_str()) {
                println!("{}", path);
            }
        }
        "glob" | "grep" => {
            if let Some(pattern) = tool.input.get("pattern").and_then(|v| v.as_str()) {
                println!("'{}'", pattern);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authoritative_diff_text_survives_history_conversion_and_serialization() {
        let text =
            "Edited f\n\nFile diff:\n```diff\n--- f\n+++ f\n@@ -39,1 +39,1 @@\n-old\n+new\n```\n";
        let blocks = tool_output_to_content_blocks(
            "edit-call".into(),
            "edit",
            cap_tool_output_for_history("edit", ToolOutput::new(text)),
        );
        let serialized = serde_json::to_string(&blocks).unwrap();
        let restored: Vec<ContentBlock> = serde_json::from_str(&serialized).unwrap();
        assert!(
            matches!(&restored[0], ContentBlock::ToolResult { content, tool_use_id, .. }
            if content == text && tool_use_id == "edit-call")
        );
    }

    #[test]
    fn execution_receipts_survive_history_and_control_reduction() {
        use crate::message::Message;
        use serde_json::json;
        for (name, meta, expected) in [
            ("functions.shell_exec", json!({"exit_code":0}), Some(false)),
            ("bash", json!({"exit_code":7}), Some(true)),
            ("bash", json!({"exit_code":null}), None),
            ("bash", json!({"background":true}), None),
            (
                "bg",
                json!({"tasks":[{"is_success":true},{"is_success":null}]}),
                None,
            ),
            ("bg", json!({"task":{"is_success":false}}), Some(true)),
        ] {
            let mut call = Message::assistant_text("");
            call.content = vec![ContentBlock::ToolUse {
                id: "a".into(),
                name: name.into(),
                input: json!({}),
                thought_signature: None,
            }]
            .into();
            let mut result = Message::user("");
            // A matching string in stdout cannot override the process receipt.
            let out =
                ToolOutput::new(format!("{}Exit code: 9", "x".repeat(5000))).with_metadata(meta);
            result.content = tool_output_to_content_blocks("a".into(), name, out).into();
            let stored =
                serde_json::to_vec(&[Message::user("run"), call, result, Message::user("next")])
                    .unwrap();
            let history: Vec<Message> = serde_json::from_slice(&stored).unwrap();
            assert!(
                matches!(&history[2].content[0], ContentBlock::ToolResult {is_error, ..} if *is_error == expected)
            );
            let tags = crate::compaction::recoverable_tool_tags(&history);
            assert_eq!(tags[0].1 > 0, expected == Some(false), "{name}");
        }
    }

    #[test]
    fn cap_tool_output_leaves_small_output_unchanged() {
        let output = ToolOutput::new("short output");
        let capped = cap_tool_output_for_history("bash", output.clone());
        assert_eq!(capped.output, output.output);
    }

    #[test]
    fn cap_tool_output_adds_visible_truncation_notice() {
        let output = ToolOutput::new("x".repeat(MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY + 10));
        let capped = cap_tool_output_for_history("bash", output);
        assert!(capped.output.len() < MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY + 1_000);
        assert!(capped.output.contains("Tool output truncated by jcode"));
        assert!(capped.output.contains("tool `bash` produced"));
        assert!(capped.output.contains("Redirect large logs to a file"));
    }

    #[test]
    fn cap_sdk_tool_content_adds_same_notice() {
        let capped = cap_sdk_tool_content_for_history(
            "custom",
            "y".repeat(MAX_TOOL_OUTPUT_CHARS_FOR_HISTORY + 10),
        );
        assert!(capped.contains("Tool output truncated by jcode"));
        assert!(capped.contains("tool `custom` produced"));
    }
}

#[cfg(test)]
mod image_anchor_tests {
    use super::*;

    #[test]
    fn invalid_video_is_not_displayed_and_model_input_is_unchanged() {
        let output = ToolOutput::new("Video: screen.mp4").with_image("video/mp4", "bytes");
        assert!(
            tool_output_side_pane_images("call", "read", &serde_json::Value::Null, &output)
                .is_empty()
        );
        let blocks = tool_output_to_content_blocks("call".into(), "read", output);
        assert!(
            matches!(&blocks[..], [ContentBlock::ToolResult { .. }, ContentBlock::Video { data, .. }] if data == "bytes")
        );
    }

    #[test]
    fn live_video_budget_never_suppresses_photos_or_model_blocks() {
        let mut output = ToolOutput::new("batch");
        for _ in 0..5 {
            output = output.with_image("video/webm", "GkXfow==");
        }
        let output = output.with_image("image/png", "photo");
        let media =
            tool_output_side_pane_images("call", "batch", &serde_json::Value::Null, &output);
        assert_eq!(media.len(), 5);
        assert!(media[..4].iter().all(|item| item.data == "GkXfow=="));
        assert_eq!(media[4].data, "photo");
        let blocks = tool_output_to_content_blocks("call".into(), "batch", output);
        assert_eq!(
            blocks
                .iter()
                .filter(|b| matches!(b, ContentBlock::Video { .. }))
                .count(),
            5
        );
    }

    #[test]
    fn live_batch_images_anchor_to_parent_and_have_no_history_boundary() {
        let output = ToolOutput::new("batch results")
            .with_labeled_image("image/png", "one", "first.png")
            .with_labeled_image("image/png", "two", "second.png");
        let images =
            tool_output_side_pane_images("parent-batch", "batch", &serde_json::json!({}), &output);
        assert_eq!(images.len(), 2);
        for image in &images {
            assert_eq!(
                image.anchor,
                Some(jcode_session_types::RenderedImageAnchor::ToolCall {
                    id: "parent-batch".into()
                })
            );
            assert_eq!(image.history_message_index, None);
        }
        assert_eq!(images[0].data, "one");
        assert_eq!(images[1].data, "two");
        assert_eq!(images[0].label.as_deref(), Some("first.png"));
    }
}
