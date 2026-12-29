//! Select whole public passages. Neither model output nor compacted text is a source.
use super::*;
use crate::message::{ContentBlock, Role, provider_native::visible_text_parts};
use crate::session::{Session, StoredMessage};
use serde_json::json;
use std::collections::HashSet;

struct Passage {
    source: String,
    at: i64,
    text: String,
    hinted: bool,
}

fn passages(messages: &[StoredMessage], hint: &str) -> Vec<Passage> {
    let mut batch = Vec::new();
    'messages: for m in messages.iter().rev().take(256) {
        if m.role != Role::Assistant || m.display_role.is_some() || m.id.is_empty() {
            continue;
        }
        let Some(at) = m.timestamp.map(|t| t.timestamp()) else {
            continue;
        };
        for (block, part) in visible_text_parts(&m.content).iter().enumerate().rev() {
            if part.contains("~~~") || part.contains("```") || part.contains("<system-reminder>") {
                continue;
            }
            for (index, paragraph) in part
                .split("\n\n")
                .enumerate()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                let raw = paragraph.trim();
                if raw.contains(['\n', '\r', '\t'])
                    || raw.starts_with(['#', '|', '>', '{', '['])
                    || !(6..=160).contains(&raw.chars().count())
                {
                    continue;
                }
                let text = public(raw);
                if text.is_empty() {
                    continue;
                }
                batch.push(Passage {
                    source: format!("message:{}:{block}:{index}", m.id),
                    at,
                    text,
                    hinted: hint.contains(raw),
                });
                if batch.len() == 32 {
                    break 'messages;
                }
            }
        }
    }
    batch.reverse();
    batch
}

fn canonical(s: &str) -> String {
    s.trim()
        .trim_end_matches(['。', '.', '！', '!'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn local_kind(text: &str) -> Option<&'static str> {
    let text = text.trim_start_matches(['-', ' ', '*']).to_lowercase();
    if text.contains(['?', '？']) || text.contains("如果") || text.contains("预计") {
        return None;
    }
    for (kind, markers) in [
        (
            "verification",
            &[
                "已验证",
                "已复现",
                "复测通过",
                "复测失败",
                "测试通过",
                "测试失败",
                "验证通过",
                "验证失败",
                "tests passed",
                "tests failed",
                "verified that ",
            ][..],
        ),
        (
            "decision",
            &["已决定", "已改用", "决定采用", "we decided to "][..],
        ),
        (
            "discovery",
            &["已确认", "已定位", "查明了", "我发现", "i found that "][..],
        ),
        (
            "progress",
            &[
                "已修复",
                "已完成",
                "已提交",
                "我已修复",
                "我已完成",
                "fixed ",
                "implemented ",
            ][..],
        ),
    ] {
        if markers.iter().any(|prefix| text.starts_with(prefix)) {
            return Some(kind);
        }
    }
    None
}

#[derive(Default)]
struct Known {
    sources: HashSet<String>,
    texts: HashSet<String>,
    other_end: i64,
}
impl Known {
    fn new(feed: &Feed) -> Self {
        let mut seen = Self::default();
        for n in feed
            .nodes
            .iter()
            .flat_map(|n| n.history.iter().chain(std::iter::once(n)))
        {
            if !n.source.is_empty() {
                seen.sources
                    .insert(n.source.trim_start_matches("agent:").to_owned());
            }
            if n.objective_id != feed.current {
                seen.other_end = seen.other_end.max(n.at);
                continue;
            }
            for field in [&n.title, &n.detail, &n.verification, &n.evidence] {
                if !field.is_empty() {
                    seen.texts.insert(canonical(field));
                }
            }
        }
        seen
    }
    fn missing(&mut self, p: &Passage) -> bool {
        p.at > self.other_end
            && self.sources.insert(p.source.clone())
            && self.texts.insert(canonical(&p.text))
    }
}

fn material(feed: &Feed, batch: &[Passage]) -> String {
    let existing: Vec<_> = feed
        .nodes
        .iter()
        .rev()
        .filter(|n| {
            n.objective_id == feed.current && !matches!(n.kind.as_str(), "delegation" | "task")
        })
        .take(32)
        .map(|n| json!({"title":n.title.chars().take(160).collect::<String>(),"kind":n.kind}))
        .collect();
    let public: Vec<_> = batch
        .iter()
        .enumerate()
        .map(|(index, p)| json!({"index":index,"text":p.text}))
        .collect();
    let hint: Vec<_> = batch
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.hinted.then_some(i))
        .collect();
    json!({"public":public,"existing":existing,"hint":hint}).to_string()
}

fn commit(
    path: &Path,
    goal: &str,
    batch: Vec<Passage>,
    picks: Vec<(usize, String)>,
) -> Result<bool> {
    mutate(path, |feed| {
        if feed.current != goal {
            return Ok(());
        }
        // Recheck the latest snapshot under the same lock as explicit Agent writes.
        let mut known = Known::new(feed);
        for (i, p) in batch.into_iter().enumerate() {
            let Some((_, kind)) = picks.iter().find(|(index, _)| *index == i) else {
                continue;
            };
            if !known.missing(&p) {
                continue;
            }
            if feed.current.is_empty() {
                feed.apply(&Input::default(), None)?;
            }
            feed.write_node(
                Node {
                    kind: kind.clone(),
                    title: p.text,
                    at: p.at,
                    work_id: format!("public:{}", p.source),
                    source: p.source,
                    ..Default::default()
                },
                Change::Create,
            )?;
        }
        Ok(())
    })
}

async fn recover(session: String, mut batch: Vec<Passage>) -> Result<()> {
    let key = session.clone();
    let (feed, model) = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((
            read(&path(&key)?)?,
            crate::timeline_reports::load_model(&key)?,
        ))
    })
    .await??;
    let mut known = Known::new(&feed);
    batch.retain(|p| known.missing(p));
    if batch.is_empty() {
        return Ok(());
    }
    let model = if model.is_empty() {
        crate::config::config()
            .timeline
            .report_model
            .clone()
            .unwrap_or_default()
    } else {
        model
    };
    let picks = if model.is_empty() || model == "local" {
        batch
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, p)| local_kind(&p.text).map(|kind| (i, kind.to_owned())))
            .take(5)
            .collect()
    } else {
        crate::timeline_model::select_progress(&model, &material(&feed, &batch)).await?
    };
    if picks.is_empty() {
        return Ok(());
    }
    let file = path(&session)?;
    if tokio::task::spawn_blocking(move || commit(&file, &feed.current, batch, picks)).await?? {
        crate::timeline_reports::schedule(&session);
    }
    Ok(())
}

pub(crate) fn schedule(session: &Session, start: Option<usize>) {
    if session.parent_id.is_some() || session.is_debug || session.is_canary {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let messages = &session.messages;
    let first = start.unwrap_or_else(|| {
        let prompt = messages.iter().rposition(|m| {
            m.role == Role::User && m.display_role.is_none() && m.content.iter().any(|b| {
                matches!(b, ContentBlock::Text { text, .. } if !text.trim_start().starts_with("<system-reminder>"))
            })
        });
        prompt.map_or(messages.len(), |i| i + 1)
    });
    let Some(slice) = messages.get(first..) else {
        return;
    };
    let hint = session
        .compaction
        .as_ref()
        .map_or("", |c| c.summary_text.as_str());
    let batch = passages(slice, hint);
    if batch.is_empty() {
        return;
    }
    let key = session.id.clone();
    runtime.spawn(async move {
        if recover(key, batch).await.is_err() {
            crate::logging::warn("Timeline progress recovery skipped; keeping recorded events");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Message, StreamEvent, ToolDefinition};
    use crate::provider::Provider;
    use std::sync::Arc;
    struct PublicReply;
    #[async_trait::async_trait]
    impl Provider for PublicReply {
        async fn complete(
            &self,
            _: &[Message],
            _: &[ToolDefinition],
            _: &str,
            _: Option<&str>,
        ) -> Result<crate::provider::EventStream> {
            Ok(Box::pin(futures::stream::iter([
                Ok(StreamEvent::TextDelta(
                    "已复现构建失败。未部署。\n\n我会检查输出。".into(),
                )),
                Ok(StreamEvent::MessageEnd {
                    stop_reason: Some("end_turn".into()),
                }),
            ])))
        }
        fn name(&self) -> &str {
            "timeline-test"
        }
        fn model(&self) -> String {
            "timeline-test".into()
        }
        fn fork(&self) -> Arc<dyn Provider> {
            Arc::new(Self)
        }
    }
    #[tokio::test]
    async fn public_turn_is_recorded_once_across_resume() -> Result<()> {
        let _home = crate::auth::test_sandbox::AuthTestSandbox::new()?;
        let mut agent =
            crate::agent::Agent::new(Arc::new(PublicReply), crate::tool::Registry::empty());
        let id = agent.session_id().to_owned();
        crate::timeline_reports::save_model(&id, "local")?;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        agent
            .run_once_streaming_mpsc("检查构建", vec![], None, tx)
            .await?;
        let feed = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let feed = load(&id).unwrap();
                if !feed.nodes.is_empty() {
                    break feed;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await?;
        assert_eq!(feed.nodes.len(), 1);
        assert_eq!(feed.nodes[0].title, "已复现构建失败。未部署。");
        let session = Session::load(&id)?;
        let batch = passages(&session.messages, "已复现构建失败。未部署。内部线索");
        assert_eq!(feed.nodes[0].source, batch[0].source);
        recover(id.clone(), batch).await?;
        assert_eq!(load(&id)?.revision, feed.revision);
        Ok(())
    }

    fn message(id: &str, text: &str, at: i64) -> StoredMessage {
        StoredMessage {
            id: id.into(),
            role: Role::Assistant,
            content: Message::assistant_text(text).content,
            timestamp: chrono::DateTime::from_timestamp(at, 0),
            display_role: None,
            tool_duration_ms: None,
            token_usage: None,
        }
    }
    #[test]
    fn only_visible_passages_can_be_selected() {
        let mut system = message("system", "已完成不可见操作", 1);
        system.display_role = Some(crate::session::StoredDisplayRole::System);
        let mut user = message("user", "已完成用户口述", 2);
        user.role = Role::User;
        let mut tool = message("tool", "", 3);
        tool.content = vec![ContentBlock::ToolUse {
            id: "t".into(),
            name: "shell".into(),
            input: json!({"text":"工具私有内容"}),
            thought_signature: None,
        }]
        .into();
        let batch = passages(
            &[
                system,
                user,
                tool,
                message("m", "已复现构建失败。未部署。", 4),
            ],
            "已复现构建失败。未部署。内部摘要",
        );
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].text, "已复现构建失败。未部署。");
        let input = material(&Feed::default(), &batch);
        assert!(!input.contains("内部摘要") && !input.contains("工具私有内容"));
        assert_eq!(local_kind(&batch[0].text), Some("verification"));
        assert_eq!(local_kind("我会继续等待构建。"), None);
    }
    #[test]
    fn replay_is_idempotent_and_preserves_original_time() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("feed.json");
        let messages = [
            message("m1", "已复现构建失败。", 15),
            message("m2", "已改用独立目录构建。", 29),
            message("m3", "已改用独立目录构建", 30),
        ];
        let write = |goal| {
            commit(
                &file,
                goal,
                passages(&messages, ""),
                vec![
                    (0, "verification".into()),
                    (1, "decision".into()),
                    (2, "decision".into()),
                    (42, "progress".into()),
                ],
            )
        };
        assert!(write("")?);
        let feed = read(&file)?;
        assert_eq!(feed.nodes.len(), 2);
        assert_eq!(feed.nodes[0].at, 15);
        assert_eq!(feed.nodes[1].source, "message:m2:0:0");
        assert!(
            feed.nodes
                .iter()
                .all(|n| n.status.is_empty() && n.task_ids.is_empty())
        );
        assert!(!write("main")?);
        assert_eq!(read(&file)?.revision, feed.revision);
        let later = [message("m4", "已验证恢复成功。", 44)];
        let commit_later = || {
            commit(
                &file,
                "main",
                passages(&later, ""),
                vec![(0, "verification".into())],
            )
        };
        update(
            &file,
            &Input {
                events: vec![Event {
                    title: "已验证恢复成功".into(),
                    kind: "verification".into(),
                    work_id: "build".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            None,
        )?;
        assert!(!commit_later()?);
        update(
            &file,
            &Input {
                objective: Some("next".into()),
                ..Default::default()
            },
            None,
        )?;
        assert!(!commit(
            &file,
            "main",
            passages(&[message("m5", "已完成前一项目修订。", 50)], ""),
            vec![(0, "progress".into())]
        )?);
        assert_eq!(read(&file)?.current, "next");
        Ok(())
    }
}
