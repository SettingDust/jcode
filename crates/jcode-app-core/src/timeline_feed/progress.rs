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

mod local;
use local::local_kind;

// Only an explicit, complete check name can connect two standalone verdicts.
// A shared tool, timestamp, number of tests or task label is not an identity.
fn check_verdict(text: &str) -> Option<(&str, bool)> {
    let line = text.trim_end_matches(['。', '.', '！', '!']);
    let (name, passed) = [
        ("复测通过", true),
        ("测试通过", true),
        ("测试失败", false),
        ("复测失败", false),
        (" tests passed", true),
        (" tests failed", false),
    ]
    .into_iter()
    .find_map(|(suffix, passed)| line.strip_suffix(suffix).map(|name| (name.trim(), passed)))?;
    let key = name.strip_prefix('`')?.strip_suffix('`')?;
    (key.len() >= 5
        && key.contains([':', '_', '/', '.'])
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "_:-./".contains(c)))
    .then_some((key, passed))
}

fn prior_check<'a>(feed: &'a Feed, text: &str) -> Option<(&'a Node, bool)> {
    let (name, passed) = check_verdict(text)?;
    let mut hits = feed
        .nodes
        .iter()
        .filter(|n| {
            n.objective_id == feed.current
                && n.source.starts_with("message:")
                && n.work_id.starts_with("public:")
                && n.kind == "verification"
        })
        .filter_map(|n| {
            let (key, old) = check_verdict(&n.title)?;
            (key == name).then_some((n, old == passed))
        });
    let hit = hits.next()?;
    hits.next().is_none().then_some(hit)
}

fn revision_ids(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|id| {
            (7..=40).contains(&id.len())
                && id.bytes().all(|c| c.is_ascii_hexdigit())
                && id.bytes().any(|c| c.is_ascii_alphabetic())
        })
}

#[derive(Default)]
struct Known {
    sources: HashSet<String>,
    texts: HashSet<String>,
    revisions: HashSet<String>,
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
            if !n.evidence.is_empty() || n.title.contains("提交") {
                seen.revisions.extend(
                    revision_ids(&n.evidence)
                        .chain(revision_ids(&n.title))
                        .map(str::to_owned),
                );
            }
            for field in [&n.title, &n.detail, &n.verification, &n.evidence] {
                if !field.is_empty() {
                    seen.texts.insert(canonical(field));
                }
            }
        }
        seen
    }
    fn repeated_delivery(&self, text: &str) -> bool {
        if !text.contains("提交")
            || [
                "失败",
                "撤销",
                "回退",
                "回滚",
                "未提交",
                "已部署",
                "已推送",
                "阻塞",
            ]
            .iter()
            .any(|x| text.contains(x))
        {
            return false;
        }
        let mut ids = revision_ids(text);
        ids.next().is_some_and(|id| self.revisions.contains(id)) && ids.next().is_none()
    }
    fn missing(&mut self, p: &Passage) -> bool {
        p.at > self.other_end
            && self.sources.insert(p.source.clone())
            && !self.repeated_delivery(&p.text)
            && (check_verdict(&p.text).is_some() || self.texts.insert(canonical(&p.text)))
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
            let mut work_id = format!("public:{}", p.source);
            let mut change = Change::Create;
            if kind == "verification"
                && let Some((previous, unchanged)) = prior_check(feed, &p.text)
            {
                if unchanged || previous.at >= p.at {
                    continue;
                }
                work_id.clone_from(&previous.work_id);
                change = Change::Update;
            }
            feed.write_node_at(
                Node {
                    kind: kind.clone(),
                    title: p.text,
                    work_id,
                    source: p.source,
                    ..Default::default()
                },
                change,
                p.at,
            )?;
        }
        Ok(())
    })
}

// Prefer concrete faults and decisions over routine status recaps. Retain chronology
// at commit time, even when a more important item was selected first.
fn local_picks(batch: &[Passage], feed: &Feed) -> Vec<(usize, String)> {
    // Count earlier selections too. Otherwise removing the chosen paragraph
    // before selection promotes a different paragraph on every replay.
    let mut progress_blocks: HashSet<_> = feed
        .nodes
        .iter()
        .filter(|n| n.kind == "progress" && n.source.starts_with("message:"))
        .filter_map(|n| n.source.rsplit_once(':').map(|(block, _)| block))
        .collect();
    let mut picks: Vec<_> = batch
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(i, p)| {
            let kind = local_kind(&p.text)?;
            if kind == "progress"
                && let Some((block, _)) = p.source.rsplit_once(':')
                && !progress_blocks.insert(block)
            {
                return None;
            }
            Some((i, kind.to_owned()))
        })
        .collect();
    picks.sort_by_key(|(i, kind)| {
        let text = &batch[*i].text;
        if check_verdict(text).is_some()
            || ["失败", "超时", "复现", "复测", "复拍", "暴露", "failed"]
                .iter()
                .any(|x| text.contains(x))
        {
            0
        } else if matches!(kind.as_str(), "discovery" | "decision") {
            1
        } else if kind == "verification" {
            2
        } else {
            3
        }
    });
    picks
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
    // A final response can repeat a recorded commit in a different paragraph.
    // Suppress its generic completion headline, never its discoveries or failures.
    let delivered: HashSet<_> = batch
        .iter()
        .filter(|p| known.repeated_delivery(&p.text))
        .filter_map(|p| p.source.rsplit_once(':').map(|(block, _)| block.to_owned()))
        .collect();
    // Replaying a full batch must not promote the next five previously skipped items.
    let remaining = 5usize.saturating_sub(
        batch
            .iter()
            .filter(|p| known.sources.contains(&p.source))
            .count(),
    );
    if remaining == 0 {
        return Ok(());
    }
    batch.retain(|p| {
        let headline = p
            .source
            .rsplit_once(':')
            .is_some_and(|(block, index)| index == "0" && delivered.contains(block))
            && (p.text.contains("已完成") || p.text.contains("已经完成"))
            && !p.text.contains("失败")
            && !p.text.contains("超时")
            && !p.text.contains("阻塞");
        !headline && known.missing(p)
    });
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
    let mut picks: Vec<(usize, String)> = if model.is_empty() || model == "local" {
        local_picks(&batch, &feed)
    } else {
        crate::timeline_model::select_progress(&model, &material(&feed, &batch)).await?
    };
    picks.truncate(remaining);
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
    #[tokio::test]
    async fn replay_over_the_limit_does_not_keep_adding_older_results() -> Result<()> {
        let _home = crate::auth::test_sandbox::AuthTestSandbox::new()?;
        let id = "timeline-public-batch";
        crate::timeline_reports::save_model(id, "local")?;
        let mut messages = vec![message("bug", "首轮测试失败。", 10)];
        for i in 1..=8 {
            messages.push(message(
                &format!("m{i}"),
                &format!("已完成第 {i} 个改动。"),
                10 + i,
            ));
        }
        recover(id.into(), passages(&messages, "")).await?;
        let before = load(id)?;
        assert_eq!(before.nodes.len(), 5);
        assert_eq!(before.nodes[0].title, "首轮测试失败。");
        recover(id.into(), passages(&messages, "")).await?;
        assert_eq!(load(id)?.revision, before.revision);
        Ok(())
    }
    #[tokio::test]
    async fn repeated_multi_paragraph_reply_does_not_promote_siblings() -> Result<()> {
        let _home = crate::auth::test_sandbox::AuthTestSandbox::new()?;
        let id = "timeline-public-paragraphs";
        crate::timeline_reports::save_model(id, "local")?;
        let messages = [message(
            "multi",
            "终端已接入共享投影。\n\n两端均已接入三档阅读。",
            10,
        )];
        for _ in 0..2 {
            recover(id.into(), passages(&messages, "")).await?;
            assert_eq!(load(id)?.nodes.len(), 1);
        }
        Ok(())
    }
    #[test]
    fn same_commit_does_not_hide_a_rollback_or_later_failure() {
        let known = Known {
            revisions: HashSet::from(["afe123456".into()]),
            ..Default::default()
        };
        assert!(known.repeated_delivery("已完成修复，本地提交 `afe123456`。"));
        for text in [
            "已回滚提交 afe123456。",
            "提交 afe123456 后测试失败。",
            "已提交 afe123456 和 bfe123456。",
            "已提交 afe123457。",
        ] {
            assert!(!known.repeated_delivery(text));
        }
    }
    #[test]
    fn explicit_check_recovery_preserves_failure_and_rejects_late_verdict() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("events.json");
        let write = |id: &str, text: &str, at| {
            let batch = passages(&[message(id, text, at)], "");
            let kind = local_kind(text).unwrap();
            commit(&path, &read(&path)?.current, batch, vec![(0, kind.into())])
        };
        assert!(write("a", "`layout::minutes` 测试失败。", 10)?);
        assert!(write("b", "`layout::minutes` 复测通过。", 20)?);
        assert!(!write("c", "`layout::minutes` 测试失败。", 15)?);
        assert!(!write("d", "`layout::minutes` 测试通过。", 21)?);
        let feed = read(&path)?;
        assert_eq!(feed.nodes.len(), 1);
        let node = &feed.nodes[0];
        assert_eq!(node.at, 20);
        assert_eq!(node.history[0].at, 10);
        assert_eq!(node.history[0].source, "message:a:0:0");
        assert_eq!(node.source, "message:b:0:0");
        assert!(write("e", "`layout::minutes` 测试失败。", 30)?);
        assert!(write("f", "`layout::hours` 测试通过。", 31)?);
        assert_eq!(read(&path)?.nodes.len(), 2);
        Ok(())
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
