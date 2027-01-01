//! Branches own disjoint suffixes. Only `messages` is sent to the provider.
use super::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Branch {
    id: String,
    pub(super) parent: Option<String>,
    pub(super) messages: Vec<StoredMessage>,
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
    let safe = crate::message::redact_secrets(s);
    let mut chars = safe.trim().chars();
    let mut preview: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() {
        preview.push('…')
    }
    preview
}

fn tree_event(
    m: &StoredMessage,
) -> Option<(
    &'static str,
    std::borrow::Cow<'_, str>,
    Option<(&str, Option<bool>)>,
)> {
    for block in &m.content {
        if let ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } = block
        {
            return Some((
                "tool",
                content.as_str().into(),
                Some((tool_use_id, *is_error)),
            ));
        }
    }
    if m.id.starts_with("branch_summary_") {
        return Some(("summary", text(m).into(), None));
    }
    if !is_visible_conversation_message(m) {
        return None;
    }
    let mut body = text(m);
    if body.trim().is_empty() {
        if m.content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
        {
            return None;
        }
        body = "[附件]".to_owned();
    }
    Some((
        if m.role == Role::Assistant {
            "assistant"
        } else {
            "user"
        },
        body.into(),
        None,
    ))
}

impl Session {
    /// Annotate a single path, without carrying an owner across a fork or live boundary.
    pub fn annotate_tree_entries(entries: &mut [Value]) {
        let mut owner: Option<usize> = None;
        for i in 0..entries.len() {
            let (prefix, tail) = entries.split_at_mut(i);
            let row = &mut tail[0];
            let kind = match row["role"].as_str() {
                _ if row["toolId"].is_string() || row["kind"] == "tool" => "tool",
                Some("user") => "user",
                Some("assistant") => "assistant",
                Some("summary") => "summary",
                _ => "tool",
            };
            row["kind"] = json!(kind);
            let current = row["current"] == true;
            if matches!(kind, "user" | "assistant") {
                owner = Some(i);
                row["group"] =
                    json!({"tools":0,"summaries":0,"failed":0,"containsCurrent":current});
            } else if let Some(index) = owner {
                let message = &mut prefix[index];
                row["ownerId"] = message["id"].clone();
                let group = &mut message["group"];
                let field = if kind == "tool" { "tools" } else { "summaries" };
                group[field] = json!(group[field].as_u64().unwrap() + 1);
                if kind == "tool" && row["isError"] == true {
                    group["failed"] = json!(group["failed"].as_u64().unwrap() + 1);
                }
                if current {
                    group["containsCurrent"] = json!(true);
                }
            }
        }
    }

    fn tree_detail(&self, command: &Value) -> Result<Value> {
        let id = command["id"].as_str().context("缺少事件 ID")?;
        let offset = command
            .get("offset")
            .map_or(Some(0), Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .context("无效的详情偏移量")?;
        let raw = if id == "compaction" {
            self.tree_compaction()
                .context("摘要已失效")?
                .summary_text
                .as_str()
                .into()
        } else {
            let m = self
                .messages
                .iter()
                .chain(self.branches.iter().flat_map(|b| &b.messages))
                .find(|m| m.id == id)
                .context("消息已失效")?;
            tree_event(m).context("事件已失效")?.1
        };
        let safe = crate::message::redact_secrets(&raw);
        let mut chars = safe.chars().skip(offset);
        let page: String = chars.by_ref().take(4096).collect();
        let next = chars.next().map(|_| offset + 4096);
        Ok(
            json!({"detail":{"revision":command["revision"],"id":id,"text":page,"offset":offset,"next":next}}),
        )
    }

    fn tree_compaction(&self) -> Option<&StoredCompactionState> {
        self.compaction.as_deref().filter(|state| {
            !state.summary_text.trim().is_empty()
                && (1..=self.messages.len()).contains(&state.compacted_count)
        })
    }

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
        let numbers: HashMap<_, _> = self
            .rewind_target_stored_indices()
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, i + 1))
            .collect();
        // Entry order defines the path. Only a branch needs its fork parent.
        let project = |messages: &[StoredMessage], parent: Option<&str>, active: bool| {
            let mut rows = Vec::new();
            let mut tools = HashMap::new();
            // Collect only prefixes leading to this fork, nearest ancestor first.
            let mut prefixes = Vec::new();
            let mut fork = parent;
            while let Some(id) = fork {
                if let Some(i) = self.messages.iter().position(|m| m.id == id) {
                    prefixes.push(&self.messages[..=i]);
                    break;
                }
                let Some((branch, i)) = self
                    .branches
                    .iter()
                    .find_map(|b| b.messages.iter().position(|m| m.id == id).map(|i| (b, i)))
                else {
                    break;
                };
                prefixes.push(&branch.messages[..=i]);
                if prefixes.len() > self.branches.len() {
                    break;
                }
                fork = branch.parent.as_deref();
            }
            for m in prefixes.into_iter().rev().flatten() {
                for block in &m.content {
                    if let ContentBlock::ToolUse {
                        id, name, input, ..
                    } = block
                    {
                        tools.insert(id.as_str(), (name.as_str(), input));
                    }
                }
            }
            for (i, m) in messages.iter().enumerate() {
                for block in &m.content {
                    if let ContentBlock::ToolUse {
                        id, name, input, ..
                    } = block
                    {
                        tools.insert(id.as_str(), (name.as_str(), input));
                    }
                }
                let Some((role, body, tool)) = tree_event(m) else {
                    continue;
                };
                let info = tool.and_then(|(id, _)| tools.get(id));
                let role = info.map_or(role, |(name, _)| *name);
                let mut row = json!({"id":m.id,"role":role,"text":excerpt(&body),"current":false});
                if active && let Some(number) = numbers.get(&i) {
                    row["number"] = json!(number);
                }
                if body.trim().chars().nth(180).is_some() {
                    row["truncated"] = json!(true);
                }
                if let Some((id, error)) = tool {
                    let intent = info
                        .and_then(|(_, input)| crate::message::ToolCall::intent_from_input(input))
                        .map(|s| excerpt(&s));
                    row["toolId"] = json!(id);
                    if let Some(intent) = intent {
                        row["intent"] = json!(intent);
                    }
                    if let Some(error) = error {
                        row["isError"] = json!(error);
                    }
                }
                rows.push(row);
            }
            rows
        };
        let mut entries = project(&self.messages, None, true);
        // A stored summary is a projection at a real boundary, never a provider message.
        if let Some(state) = self.tree_compaction() {
            let covered: HashSet<_> = self.messages[..state.compacted_count]
                .iter()
                .map(|m| m.id.as_str())
                .collect();
            let at = entries.partition_point(|row| covered.contains(row["id"].as_str().unwrap()));
            let mut summary = json!({"id":"compaction", "role":"summary", "text":excerpt(&state.summary_text), "current":false});
            if state.summary_text.trim().chars().nth(180).is_some() {
                summary["truncated"] = json!(true);
            }
            entries.insert(at, summary);
        }
        if let Some(last) = entries.last_mut() {
            last["current"] = json!(true)
        }
        Self::annotate_tree_entries(&mut entries);
        let branches: Vec<_> = self
            .branches
            .iter()
            .map(|b| {
                let mut rows = project(&b.messages, b.parent.as_deref(), false);
                Self::annotate_tree_entries(&mut rows);
                json!({"id":b.id,"parent":b.parent,"entries":rows})
            })
            .collect();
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
                let user = rows[n]["kind"] == "user";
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
            if op == "detail" {
                return self.tree_detail(command);
            }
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
        match row["kind"].as_str().unwrap_or(role) {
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
    fn session_tree_mixed_groups_and_orphans() {
        let mut rows = vec![
            json!({"role":"summary","id":"orphan"}),
            json!({"role":"user","id":"u"}),
            json!({"role":"read","id":"r"}),
            json!({"role":"assistant","id":"a"}),
            json!({"role":"summary","id":"s"}),
            json!({"role":"user","toolId":"t","isError":true,"current":true}),
        ];
        Session::annotate_tree_entries(&mut rows);
        assert!(rows[0].get("ownerId").is_none());
        assert!(rows[1].get("ownerId").is_none());
        assert_eq!(rows[2]["ownerId"], "u");
        assert_eq!(rows[1]["group"]["containsCurrent"], false);
        assert_eq!(rows[4]["ownerId"], "a");
        assert_eq!(rows[5]["kind"], "tool");
        assert_eq!(rows[5]["ownerId"], "a");
        assert_eq!(
            rows[3]["group"],
            json!({"tools":1,"failed":1,"summaries":1,"containsCurrent":true})
        );
    }

    #[test]
    fn session_tree_branch_tool_identity_and_detail() -> Result<()> {
        let mut s = Session::create_with_id("session_tools".into(), None, None);
        let root = user(&mut s, "start");
        let add = |s: &mut Session, name: &str| {
            let hidden = s.add_message(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "shared".into(),
                    name: name.into(),
                    input: json!({"intent":name}),
                    thought_signature: None,
                }],
            );
            let result = s.add_message(
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: "shared".into(),
                    content: format!("output {name}"),
                    is_error: Some(true),
                }],
            );
            (hidden, result)
        };
        let cut = s.messages.len();
        let (hidden, archived) = add(&mut s, "read");
        s.archive_tail(cut, Some(root));
        add(&mut s, "write");
        let view = s.tree_view();
        let owner = &view["entries"][0];
        assert_eq!(owner["number"], 1);
        assert_eq!(view["branches"][0]["parent"], owner["id"]);
        let event = &view["entries"][1];
        assert_eq!(event["ownerId"], owner["id"]);
        assert!(event.get("at").is_none() && event.get("parent").is_none());
        assert!(event.get("number").is_none());
        assert_eq!(event["role"], "write");
        assert_eq!(view["entries"][1]["intent"], "write");
        assert_eq!(view["entries"][0]["group"]["failed"], 1);
        let branch = &view["branches"][0]["entries"][0];
        assert_eq!(branch["role"], "read");
        assert_eq!(branch["intent"], "read");
        assert!(branch.get("ownerId").is_none());
        let mut cmd = json!({"op":"detail","revision":view["revision"],"id":archived});
        assert_eq!(s.session_tree(&cmd)?["detail"]["text"], "output read");
        cmd["id"] = json!(hidden);
        assert!(s.session_tree(&cmd).is_err());
        Ok(())
    }

    #[test]
    fn session_tree_detail_unicode_pages_and_revision() -> Result<()> {
        let mut s = Session::create_with_id("session_pages".into(), None, None);
        let boundary = format!("{} sk-{} 末尾", "界".repeat(170), "x".repeat(60));
        let safe = crate::message::redact_secrets(&boundary);
        assert_eq!(excerpt(&boundary), excerpt(&safe));
        let raw = format!(
            "{} sk-{} 末尾保留足够字符用于翻页",
            "界".repeat(4088),
            "x".repeat(60)
        );
        let id = user(&mut s, &raw);
        let view = s.tree_view();
        assert_eq!(view["entries"][0]["truncated"], true);
        let mut cmd = json!({"op":"detail","revision":view["revision"],"id":id});
        let first = s.session_tree(&cmd)?;
        let page = &first["detail"];
        assert_eq!(page["offset"], 0);
        assert_eq!(page["next"], 4096);
        cmd["offset"] = page["next"].clone();
        let last = s.session_tree(&cmd)?;
        assert!(last["detail"]["next"].is_null());
        let combined =
            page["text"].as_str().unwrap().to_owned() + last["detail"]["text"].as_str().unwrap();
        assert_eq!(combined, crate::message::redact_secrets(&raw));
        assert_eq!(view, s.tree_view());
        cmd["revision"] = json!("stale");
        assert!(s.session_tree(&cmd).is_err());
        Ok(())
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
        let cmd = json!({"op":"detail","revision":s.tree_revision(),"id":"compaction"});
        assert_eq!(s.session_tree(&cmd)?["detail"]["text"], "history");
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
