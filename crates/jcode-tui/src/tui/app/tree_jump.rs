use super::{App, DisplayMessage, DisplayMessageRoleExt};
use serde_json::Value;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Jump {
    target: Option<(usize, Instant)>,
    session: String,
    pending: bool,
    pub(super) resolved: Cell<Option<Option<usize>>>,
    loading: Option<(Value, usize, Instant)>,
}

#[test]
fn tree_jump_source_ids_win_over_preview_and_duplicate_tool_ids() {
    use serde_json::json;
    let mut first = DisplayMessage::user("edited".to_owned());
    first.source_message_id = Some("a".into());
    let mut second = DisplayMessage::user("same".to_owned());
    second.source_message_id = Some("b".into());
    let tool = |id: &str| {
        let mut row = DisplayMessage::tool(
            "result".to_owned(),
            crate::message::ToolCall {
                id: "reused".into(),
                name: "read".into(),
                input: json!({}),
                intent: None,
                thought_signature: None,
            },
        );
        row.source_message_id = Some(id.into());
        row
    };
    let messages = [first, second, tool("a"), tool("b")];
    let mut entries = [json!({"id":"a","role":"user","text":"same"})];
    assert_eq!(display_index(&entries, 0, &messages), Some(0));
    assert_eq!(display_index(&entries, 0, &messages[1..]), None);
    entries[0]["toolId"] = json!("reused");
    assert_eq!(display_index(&entries, 0, &messages), Some(2));
}

// Count equal prompts from the loaded end only when the source ID is unavailable.
fn display_index(entries: &[Value], pos: usize, messages: &[DisplayMessage]) -> Option<usize> {
    let entry = &entries[pos];
    let id = entry["id"].as_str()?;
    let tool_id = entry["toolId"].as_str();
    if let Some(index) = messages.iter().position(|m| {
        m.source_message_id.as_deref() == Some(id)
            && m.tool_data.as_ref().map(|tool| tool.id.as_str()) == tool_id
    }) {
        return Some(index);
    }
    // Unidentified live rows and older peers still need occurrence matching. Never
    // substitute an already identified row for a different source message.
    if let Some(tool) = entry["toolId"].as_str() {
        let later = entries[pos + 1..]
            .iter()
            .filter(|e| e["toolId"] == tool)
            .count();
        return messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, m)| m.tool_data.as_ref().is_some_and(|t| t.id == tool))
            .nth(later)
            .filter(|(_, m)| m.source_message_id.is_none())
            .map(|(i, _)| i);
    }
    let role = entry["role"].as_str()?;
    let text = entry["text"].as_str()?;
    if text.is_empty() || !matches!(role, "assistant" | "user") {
        return None;
    }
    let later = entries[pos + 1..]
        .iter()
        .filter(|e| e["role"] == role && e["text"] == text)
        .count();
    messages
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| {
            if m.effective_role() != role {
                return false;
            }
            let safe = crate::message::redact_secrets(&m.content);
            let mut chars = safe.trim().chars();
            let mut preview: String = chars.by_ref().take(180).collect();
            if chars.next().is_some() {
                preview.push('…');
            }
            preview == text
        })
        .nth(later)
        .filter(|(_, m)| m.source_message_id.is_none())
        .map(|(i, _)| i)
}

impl App {
    pub(super) fn jump_to_tree_event(&mut self, command: &Value) {
        self.tree.jump.loading = None;
        let session = self
            .remote_session_id
            .as_ref()
            .unwrap_or(&self.session.id)
            .clone();
        let Some(tree) = self.tree_snapshot.as_deref().filter(|tree| {
            tree["session"] == session
                && command["revision"].is_string()
                && tree["revision"] == command["revision"]
        }) else {
            self.tree_error("会话树已更新，请重新选择事件".into());
            return;
        };
        let entries = tree["entries"].as_array().map_or(&[][..], Vec::as_slice);
        let Some(pos) = entries
            .iter()
            .position(|e| e["id"].is_string() && e["id"] == command["id"])
        else {
            self.tree_error("只能跳转到当前路径的聊天事件".into());
            return;
        };
        let Some(index) = display_index(entries, pos, &self.display_messages) else {
            let history = &self.compacted_history_lazy;
            if history.remaining_messages > 0
                && !self.is_processing
                && entries[pos]["role"] != "summary"
            {
                let visible = history.visible_messages;
                let next = history
                    .total_messages
                    .min(visible.saturating_add((entries.len() - pos).max(128)));
                if next > visible {
                    self.tree.jump = Jump {
                        session,
                        loading: Some((command.clone(), visible, Instant::now())),
                        ..Default::default()
                    };
                    if self.is_remote {
                        if self.recent_history_paging.request.is_none() {
                            self.compacted_history_lazy.pending_request_visible = Some(next);
                        }
                    } else {
                        self.apply_local_compacted_history_window(next);
                    }
                    self.set_status_notice("正在加载目标聊天记录…");
                    return;
                }
            }
            self.tree_error("聊天记录中没有找到对应事件".into());
            return;
        };
        if crate::tui::ui::prepare::tool_fold::expand_for_jump(
            &self.display_messages,
            index,
            &mut self.expanded_tools,
        ) {
            self.expanded_images_version = self.expanded_images_version.wrapping_add(1);
        }
        self.tree.finish_jump();
        self.pending_history_anchor = None;
        self.tool_fold_pause = None;
        self.mouse_scroll_queue = 0;
        self.pause_chat_auto_scroll();
        self.tree.jump = Jump {
            target: Some((index, Instant::now())),
            session,
            pending: true,
            ..Default::default()
        };
        self.request_full_repaint();
    }

    pub(super) fn active_tree_jump(&self) -> Option<(usize, bool)> {
        let jump = &self.tree.jump;
        let (index, _) = jump.target?;
        (self.auto_scroll_paused
            && jump.session == *self.remote_session_id.as_ref().unwrap_or(&self.session.id))
        .then_some((index, jump.pending))
    }

    pub(super) fn reconcile_tree_jump(&mut self) -> bool {
        let jump = &mut self.tree.jump;
        if jump.target.is_none() && jump.loading.is_none() {
            return false;
        }
        if jump.session != *self.remote_session_id.as_ref().unwrap_or(&self.session.id) {
            *jump = Jump::default();
            self.finish_tree_request(Some("会话已切换"));
            return false;
        }
        if let Some((command, visible, start)) = &jump.loading {
            if self.compacted_history_lazy.visible_messages > *visible {
                let command = command.clone();
                jump.loading = None;
                self.jump_to_tree_event(&command);
                return true;
            }
            if start.elapsed() > Duration::from_secs(15) {
                jump.loading = None;
                self.tree_error("加载聊天记录超时，请重试".into());
                return true;
            }
            return false;
        }
        if let Some(row) = jump.resolved.take() {
            jump.pending = false;
            if let Some(row) = row {
                self.scroll_offset = row;
                self.finish_tree_request(None);
            } else {
                *jump = Jump::default();
                self.finish_tree_request(Some("该事件没有可显示的聊天内容"));
                self.set_status_notice("该事件没有可显示的聊天内容");
            }
            return true;
        }
        if !self.auto_scroll_paused
            || jump
                .target
                .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(2))
        {
            let interrupted = jump.pending;
            *jump = Jump::default();
            if interrupted {
                self.finish_tree_request(Some("聊天定位已中断"));
            }
            return true;
        }
        false
    }
}
