//! Branches own disjoint suffixes. Only `messages` is sent to the provider.
use super::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Branch {
    id: String,
    parent: Option<String>,
    messages: Vec<StoredMessage>,
}

fn text(m: &StoredMessage) -> String {
    m.content
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn excerpt(s: &str) -> String {
    let mut chars = s.trim().chars();
    let mut preview: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() {
        preview.push('…')
    }
    crate::message::redact_secrets(&preview)
}

impl Session {
    fn tree_revision(&self) -> String {
        let mut h = DefaultHasher::new();
        self.id.hash(&mut h);
        if let Some(state) = &self.compaction {
            state.compacted_count.hash(&mut h);
            state.summary_text.hash(&mut h);
        }
        for b in &self.branches {
            b.id.hash(&mut h);
            b.parent.hash(&mut h);
        }
        for m in &self.messages {
            m.id.hash(&mut h)
        }
        format!("{:016x}", h.finish())
    }

    fn tree_view(&self) -> Value {
        let mut tools = HashMap::new();
        let all = || {
            self.messages
                .iter()
                .chain(self.branches.iter().flat_map(|b| b.messages.iter()))
        };
        for m in all() {
            for b in &m.content {
                if let ContentBlock::ToolUse { id, name, input, .. } = b {
                    tools.insert(id.as_str(), (name.as_str(), crate::message::ToolCall::intent_from_input(input).map(|s| excerpt(&s))));
                }
            }
        }
        let numbers: HashMap<_, _> = self
            .rewind_target_stored_indices()
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, i + 1))
            .collect();
        let project = |messages: &[StoredMessage], mut parent: Option<String>, active: bool| {
            let mut rows = Vec::new();
            for (i, m) in messages.iter().enumerate() {
                let mut tool = None;
                let (role, body) = if let Some(result) = m.content.iter().find_map(|b| match b {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } => {
                        let info = tools.get(tool_use_id.as_str());
                        tool = Some((tool_use_id, info.and_then(|(_, intent)| intent.as_deref()), is_error));
                        Some((info.map_or("tool", |(name, _)| *name), excerpt(content)))
                    },
                    _ => None,
                }) {
                    result
                } else if m.id.starts_with("branch_summary_") {
                    ("summary", excerpt(&text(m)))
                } else {
                    if !is_visible_conversation_message(m) {
                        continue;
                    }
                    let body = text(m);
                    if body.trim().is_empty()
                        && m.content
                            .iter()
                            .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
                    {
                        continue;
                    }
                    let role = if m.role == Role::Assistant {
                        "assistant"
                    } else {
                        "user"
                    };
                    (
                        role,
                        if body.trim().is_empty() {
                            "[附件]".to_owned()
                        } else {
                            excerpt(&body)
                        },
                    )
                };
                let mut row = json!({"id":m.id,"parent":parent,"role":role,"text":body,"current":false,"number":if active{numbers.get(&i)}else{None},"at":m.timestamp});
                if let Some((id, intent, error)) = tool {
                    row["toolId"] = json!(id);
                    row["intent"] = json!(intent);
                    row["isError"] = json!(error);
                }
                rows.push(row);
                parent = Some(m.id.clone());
            }
            rows
        };
        let mut entries = project(&self.messages, None, true);
        // A stored summary is a projection at a real boundary, never a provider message.
        if let Some(state) = &self.compaction
            && !state.summary_text.trim().is_empty()
            && (1..=self.messages.len()).contains(&state.compacted_count)
        {
            let covered: HashSet<_> = self.messages[..state.compacted_count]
                .iter()
                .map(|m| m.id.as_str())
                .collect();
            let at = entries.partition_point(|row| covered.contains(row["id"].as_str().unwrap()));
            let parent = at.checked_sub(1).map(|p| entries[p]["id"].clone());
            let summary = json!({"id":"compaction", "role":"summary", "text":excerpt(&state.summary_text), "current":false,"parent":parent});
            if let Some(next) = entries.get_mut(at) {
                next["parent"] = json!("compaction");
            }
            entries.insert(at, summary);
        }
        if let Some(last) = entries.last_mut() {
            last["current"] = json!(true)
        }
        let branches:Vec<_>=self.branches.iter().map(|b|json!({"id":b.id,"parent":b.parent,"entries":project(&b.messages,b.parent.clone(),false)})).collect();
        json!({"session":self.id,"entries":entries,"branches":branches,"revision":self.tree_revision()})
    }

    fn archive_tail(&mut self, cut: usize, parent: Option<String>) {
        if cut < self.messages.len() {
            self.branches.push(Branch {
                id: new_id("branch"),
                parent,
                messages: self.messages.split_off(cut),
            })
        }
    }

    // Promote the chain from the common ancestor outward, including nested forks.
    fn promote(&mut self, id: &str) -> Result<()> {
        let mut chain = Vec::new();
        let mut index = self
            .branches
            .iter()
            .position(|b| b.id == id)
            .context("分支不存在")?;
        loop {
            let branch = self.branches.remove(index);
            let owner = branch.parent.as_ref().and_then(|p| {
                self.branches
                    .iter()
                    .position(|b| b.messages.iter().any(|m| &m.id == p))
            });
            chain.push(branch);
            if let Some(i) = owner {
                index = i
            } else {
                break;
            }
        }
        for b in chain.into_iter().rev() {
            let cut = match &b.parent {
                Some(p) => {
                    self.messages
                        .iter()
                        .position(|m| &m.id == p)
                        .context("分叉点已失效")?
                        + 1
                }
                None => self
                    .messages
                    .iter()
                    .take_while(|m| !is_visible_conversation_message(m))
                    .count(),
            };
            if self
                .compaction
                .as_ref()
                .is_some_and(|s| cut < s.compacted_count)
            {
                self.compaction = None;
            }
            self.archive_tail(cut, b.parent);
            self.messages.extend(b.messages);
        }
        Ok(())
    }

    fn remove_descendants(&mut self, mut removed: HashSet<String>) {
        loop {
            let count = self.branches.len();
            self.branches.retain(|b| {
                if b.parent.as_ref().is_some_and(|id| removed.contains(id)) {
                    removed.extend(b.messages.iter().map(|m| m.id.clone()));
                    false
                } else {
                    true
                }
            });
            if self.branches.len() == count {
                break;
            }
        }
        self.omitted_response_after
            .retain(|id| !removed.contains(id));
    }

    fn edit_tree(&mut self, op: &str, id: &str) -> Result<Option<String>> {
        let mut refill = None;
        match op {
            "delete" => {
                let i = self
                    .branches
                    .iter()
                    .position(|b| b.id == id)
                    .context("分支不存在")?;
                let b = self.branches.remove(i);
                self.remove_descendants(b.messages.into_iter().map(|m| m.id).collect());
            }
            "switch" => self.promote(id)?,
            "keep" | "drop" | "summary" => {
                let view = self.tree_view();
                let rows = view["entries"].as_array().unwrap();
                let n = rows
                    .iter()
                    .position(|m| m["id"] == id)
                    .context("事件已失效")?;
                let i = if id == "compaction" {
                    self.compaction
                        .as_ref()
                        .context("摘要已失效")?
                        .compacted_count
                        - 1
                } else {
                    self.messages
                        .iter()
                        .position(|m| m.id == id)
                        .context("消息已失效")?
                };
                let user = rows[n]["role"] == "user";
                if user {
                    refill = Some(text(&self.messages[i]));
                }
                let cut = i + usize::from(!user);
                let start = n + usize::from(!user);
                ensure!(start < rows.len(), "已经位于当前事件");
                let parent = rows[..start]
                    .iter()
                    .rev()
                    .find(|r| r["id"] != "compaction")
                    .map(|r| r["id"].as_str().unwrap().to_owned());
                if self
                    .compaction
                    .as_ref()
                    .is_some_and(|s| cut < s.compacted_count)
                {
                    self.compaction = None;
                }
                if op == "drop" {
                    let ids = self.messages.drain(cut..).map(|m| m.id).collect();
                    self.remove_descendants(ids);
                } else {
                    self.archive_tail(cut, parent);
                    if op == "summary" {
                        let summary = branch_summary(&rows[start..]);
                        self.add_message(
                            Role::Assistant,
                            Message::assistant_text(&summary).content,
                        );
                        self.messages.last_mut().unwrap().id = new_id("branch_summary");
                    }
                }
            }
            _ => anyhow::bail!("未知会话树操作"),
        }
        if op != "delete" {
            self.provider_session_id = None;
            self.ensure_initial_session_context_message();
        }
        self.mark_messages_full_dirty();
        self.mark_memory_profile_dirty();
        Ok(refill)
    }

    /// Edit a candidate and only publish it after the transcript and all suffixes commit.
    pub fn session_tree(&mut self, command: &Value) -> Result<Value> {
        let op = command["op"].as_str().context("缺少会话树操作")?;
        let mut refill = None;
        if op != "list" {
            ensure!(
                command["revision"] == self.tree_revision(),
                "会话已更新，请刷新会话树后重试"
            );
            ensure!(
                !self.persist_state.transcript_stripped
                    && !self.externally_stored
                    && self.migration_lease_block().is_none(),
                "当前会话不可写"
            );
            let mut next = self.clone();
            refill = next.edit_tree(op, command["id"].as_str().context("缺少事件 ID")?)?;
            next.save_prepared()?;
            *self = next;
        }
        Ok(json!({"tree":self.tree_view(),"refill":refill,"changed":op!="list"&&op!="delete"}))
    }
}

// A bounded extractive summary, independent of provider credentials and the archived branch.
fn branch_summary(rows: &[Value]) -> String {
    let mut lines = vec![format!("[历史分支摘要 · {} 个事件]", rows.len())];
    let mut tools = BTreeMap::new();
    let mut dialogue = Vec::new();
    for row in rows {
        let role = row["role"].as_str().unwrap();
        match role {
            "user" | "assistant" | "summary" => dialogue.push(format!(
                "{}：{}",
                if role == "user" { "用户" } else { "助手" },
                row["text"].as_str().unwrap()
            )),
            _ => *tools.entry(role).or_insert(0) += 1,
        }
    }
    if dialogue.len() > 8 {
        dialogue.splice(2..dialogue.len() - 6, ["…".into()]);
    }
    lines.extend(dialogue);
    if !tools.is_empty() {
        lines.push(format!(
            "工具：{}",
            tools
                .iter()
                .map(|(k, n)| format!("{k} × {n}"))
                .collect::<Vec<_>>()
                .join("、")
        ))
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(s: &mut Session, t: &str) -> String {
        s.add_message(Role::User, Message::user(t).content)
    }
    fn assistant(s: &mut Session, t: &str) -> String {
        s.add_message(Role::Assistant, Message::assistant_text(t).content)
    }

    #[test]
    fn session_tree_nested_switch_and_sqlite_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session_tree.sqlite3");
        let mut s = Session::create_with_id("session_tree".into(), None, None);
        let first = user(&mut s, "first");
        assistant(&mut s, "response");
        let last = user(&mut s, "recall me");
        let revision = s.tree_revision();
        assert_eq!(s.edit_tree("keep", &last)?.as_deref(), Some("recall me"));
        let nested = s.branches[0].id.clone();
        user(&mut s, "alternate");
        s.edit_tree("keep", &first)?;
        user(&mut s, "new path");
        s.save_sqlite(&path, true)?;
        assistant(&mut s, "new reply");
        s.save_sqlite(&path, false)?;
        let mut s = Session::load_from_path(&path)?;
        assert_eq!(s.branches.len(), 2);
        assert!(
            s.session_tree(&json!({"op":"drop","revision":revision,"id":first}))
                .is_err()
        );
        let mut deletion = s.clone();
        deletion.edit_tree("delete", &s.branches[1].id)?;
        assert!(deletion.branches.is_empty());
        assert_eq!(
            deletion.messages.last().unwrap().content_preview(),
            "new reply"
        );
        s.edit_tree("switch", &nested)?;
        assert_eq!(s.messages.last().unwrap().id, last);
        assert_eq!(s.branches.len(), 2);
        assert!(s.redacted_for_export().branches.is_empty());
        Ok(())
    }

    #[test]
    fn session_tree_compaction_boundary_is_not_a_stored_message() -> Result<()> {
        let mut s = Session::create_with_id("session_compacted".into(), None, None);
        let first = user(&mut s, "early");
        assistant(&mut s, "answer");
        user(&mut s, "late");
        s.compaction = Some(std::sync::Arc::new(StoredCompactionState {
            hierarchy: None,
            summary_text: "history".into(),
            openai_encrypted_content: None,
            covers_up_to_turn: 1,
            original_turn_count: 2,
            compacted_count: 2,
        }));
        assert_eq!(s.tree_view()["entries"][2]["role"], "summary");
        s.edit_tree("keep", "compaction")?;
        assert_eq!(s.messages.len(), 2);
        assert!(s.compaction.is_some());
        s.edit_tree("drop", &first)?;
        assert!(s.compaction.is_none());
        assert!(s.branches.is_empty());
        Ok(())
    }

    #[test]
    fn session_tree_summary_survives_source_deletion() -> Result<()> {
        let mut s = Session::create_with_id("session_summary".into(), None, None);
        user(&mut s, "start");
        let fork = assistant(&mut s, "choose");
        user(&mut s, "选项一");
        assistant(&mut s, "completed");
        s.edit_tree("summary", &fork)?;
        let id = s.branches[0].id.clone();
        s.edit_tree("delete", &id)?;
        assert!(s.branches.is_empty());
        let v = s.tree_view();
        assert_eq!(v["entries"][2]["role"], "summary");
        assert!(v["entries"][2]["text"].as_str().unwrap().contains("选项一"));
        Ok(())
    }
}
