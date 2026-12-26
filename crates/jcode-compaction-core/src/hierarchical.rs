use super::{CHARS_PER_TOKEN, ContentBlock, Message, Role, message_char_count};
use std::collections::HashSet;
use std::ops::Range;

fn starts_turn(message: &Message) -> bool {
    message.role == Role::User
        && !message
            .content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
        && message.content.iter().any(|b| match b {
            ContentBlock::Text { text, .. } => {
                let text = text.trim();
                !text.is_empty() && !text.starts_with("<system-reminder>")
            }
            ContentBlock::Image { .. } => true,
            _ => false,
        })
}

/// Pack a contiguous prefix into whole turns. The budget is soft: a turn
/// or group joined by outstanding tool calls may occupy a larger chunk.
pub fn hierarchical_ranges(
    messages: &[Message],
    chunk_tokens: usize,
    keep_recent_turns: usize,
) -> Vec<Range<usize>> {
    let mut cuts = Vec::new();
    let mut pending = HashSet::new();
    let mut turns: usize = 0;
    for (i, message) in messages.iter().enumerate() {
        if starts_turn(message) {
            if turns > 0 && pending.is_empty() {
                cuts.push((i, turns));
            }
            turns += 1;
        }
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    pending.insert(id.as_str());
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    pending.remove(tool_use_id.as_str());
                }
                _ => {}
            }
        }
    }
    if keep_recent_turns == 0 && !messages.is_empty() {
        cuts.push((messages.len(), turns));
    }

    let limit = turns.saturating_sub(keep_recent_turns);
    let mut ranges = Vec::new();
    let (mut start, mut end, mut used) = (0, 0, 0usize);
    for (cut, count) in cuts {
        if count > limit {
            break;
        }
        let cost = messages[end..cut]
            .iter()
            .map(message_char_count)
            .sum::<usize>()
            .div_ceil(CHARS_PER_TOKEN);
        if start < end && used.saturating_add(cost) > chunk_tokens {
            ranges.push(start..end);
            start = end;
            used = 0;
        }
        used = used.saturating_add(cost);
        end = cut;
    }
    if start < end {
        ranges.push(start..end);
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchical_ranges_pack_whole_turns() {
        let messages = [
            Message::user("first"),
            Message::assistant_text("answer"),
            Message::user("second"),
            Message::user("<system-reminder>internal</system-reminder>"),
            Message::user("last"),
        ];
        assert!(hierarchical_ranges(&[], 0, 0).is_empty());
        assert!(hierarchical_ranges(&messages, 1, 3).is_empty());
        assert_eq!(hierarchical_ranges(&messages, 1, 1), vec![0..2, 2..4]);
        assert_eq!(hierarchical_ranges(&messages, usize::MAX, 0), vec![0..5]);
    }

    #[test]
    fn hierarchical_ranges_protect_cross_turn_calls() {
        let mut call = Message::assistant_text("calling");
        call.content[0] = ContentBlock::ToolUse {
            id: "a".into(),
            name: "read".into(),
            input: serde_json::json!({}),
            thought_signature: None,
        };
        let messages = [
            Message::user("first"),
            call,
            Message::user("interrupt"),
            Message::tool_result("a", "ok", false),
            Message::user("last"),
        ];
        assert!(hierarchical_ranges(&messages, 1, 2).is_empty());
        assert_eq!(hierarchical_ranges(&messages, 1, 1), vec![0..4]);
        assert_eq!(hierarchical_ranges(&messages, 0, 0), vec![0..4, 4..5]);
    }
}
