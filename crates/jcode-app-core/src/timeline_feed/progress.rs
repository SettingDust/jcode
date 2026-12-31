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
pub(super) fn check_verdict(text: &str) -> Option<(&str, bool)> {
    named_check(text).map(|(name, _, passed)| (name, passed))
}

pub(super) fn named_check(text: &str) -> Option<(&str, &str, bool)> {
    let line = text.trim_end_matches(['。', '.', '！', '!']);
    let (name, verdict, passed) = [
        ("测试未通过", false),
        ("复测未通过", false),
        ("未通过", false),
        ("复测通过", true),
        ("测试通过", true),
        ("测试失败", false),
        ("复测失败", false),
        (" tests passed", true),
        (" tests failed", false),
    ]
    .into_iter()
    .find_map(|(suffix, passed)| {
        line.strip_suffix(suffix)
            .map(|name| (name.trim(), suffix.trim(), passed))
    })?;
    let key = name.strip_prefix('`')?.strip_suffix('`')?;
    (key.len() >= 5
        && key.contains([':', '_', '/', '.'])
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "_:-./".contains(c)))
    .then_some((key, verdict, passed))
}

fn prior_check<'a>(feed: &'a Feed, name: &str, passed: bool) -> Option<(&'a Node, bool)> {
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

// Only an explicit check key can supply links for a new public verdict.
// Keep the Agent's conclusion, status and evidence in a separate work item.
fn check_links(feed: &Feed, name: &str, at: i64) -> Option<Vec<String>> {
    let goal = feed.objective()?;
    let mut matches = feed
        .nodes
        .iter()
        .filter(|n| n.objective_id == goal.id && n.work_id.strip_prefix("check:") == Some(name));
    let check = matches.next()?;
    (matches.next().is_none()
        && check.kind == "verification"
        && check.at < at
        && !check.task_ids.is_empty()
        && check.task_ids.iter().all(|id| goal.owns(id)))
    .then(|| check.task_ids.clone())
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

fn material(feed: &Feed, batch: &[Passage], kept: &[(usize, String)], remaining: usize) -> String {
    let mut existing: Vec<_> = feed
        .nodes
        .iter()
        .rev()
        .filter(|n| {
            n.objective_id == feed.current && !matches!(n.kind.as_str(), "delegation" | "task")
        })
        .take(32)
        .map(|n| json!({"title":n.title.chars().take(160).collect::<String>(),"kind":n.kind}))
        .collect();
    existing.extend(
        kept.iter()
            .map(|(i, kind)| json!({"title":batch[*i].text,"kind":kind})),
    );
    let public: Vec<_> = batch
        .iter()
        .enumerate()
        .filter(|(index, _)| !kept.iter().any(|(i, _)| i == index))
        .map(|(index, p)| json!({"index":index,"text":p.text}))
        .collect();
    let hint: Vec<_> = batch
        .iter()
        .enumerate()
        .filter_map(|(i, p)| (p.hinted && !kept.iter().any(|(index, _)| *index == i)).then_some(i))
        .collect();
    json!({"public":public,"existing":existing,"hint":hint,"remaining":remaining}).to_string()
}

fn commit(
    path: &Path,
    goal: &str,
    batch: Vec<Passage>,
    picks: Vec<(usize, String)>,
) -> Result<bool> {
    mutate_stored(path, |stored| {
        let feed = &mut stored.feed;
        if feed.current != goal {
            return Ok(());
        }
        // Recheck the latest snapshot under the same lock as explicit Agent writes.
        let mut known = Known::new(feed);
        for (i, p) in batch.into_iter().enumerate() {
            // Record skips and selections together. A metadata-only change leaves
            // the public revision and the report cursor unchanged.
            if !stored.reviewed.insert(p.source.clone()) {
                continue;
            }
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
            let mut task_ids = Vec::new();
            if kind == "verification"
                && let Some((name, passed)) = check_verdict(&p.text)
            {
                task_ids = check_links(feed, name, p.at).unwrap_or_default();
                if let Some((previous, unchanged)) = prior_check(feed, name, passed) {
                    if previous.at >= p.at
                        || (unchanged && (task_ids.is_empty() || previous.task_ids == task_ids))
                    {
                        continue;
                    }
                    work_id.clone_from(&previous.work_id);
                    change = Change::Update;
                }
            }
            feed.write_node_at(
                Node {
                    task_ids,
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
            let kind = if check_verdict(&p.text).is_some() {
                "verification"
            } else {
                local_kind(&p.text)?
            };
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

async fn recover(session: String, batch: Vec<Passage>) -> Result<()> {
    let model = crate::config::config()
        .timeline
        .progress_model
        .clone()
        .unwrap_or_default();
    if recover_at(
        path(&session)?,
        &model,
        batch,
        crate::timeline_model::select_progress,
    )
    .await?
    {
        crate::timeline_reports::schedule(&session);
    }
    Ok(())
}

async fn recover_at(
    file: std::path::PathBuf,
    model: &str,
    mut batch: Vec<Passage>,
    select: impl AsyncFnOnce(&str, &str) -> Result<Vec<(usize, String)>>,
) -> Result<bool> {
    // Serialize only backfills. Explicit timeline writes never wait on inference.
    let guard = crate::timeline_reports::acquire(&file.with_extension("progress.json")).await?;
    let source = file.clone();
    let StoredFeed { feed, reviewed } =
        tokio::task::spawn_blocking(move || read_stored(&source)).await??;
    let mut known = Known::new(&feed);
    // A final response can repeat a recorded commit in a different paragraph.
    // Suppress its generic completion headline, never its discoveries or failures.
    let delivered: HashSet<_> = batch
        .iter()
        .filter(|p| known.repeated_delivery(&p.text))
        .filter_map(|p| p.source.rsplit_once(':').map(|(block, _)| block.to_owned()))
        .collect();
    // Receipts exclude previously processed passages. A fresh failure after a full
    // batch must still have a slot even if compaction includes all older messages.
    const LIMIT: usize = 5;
    batch.retain(|p| {
        let headline = p
            .source
            .rsplit_once(':')
            .is_some_and(|(block, index)| index == "0" && delivered.contains(block))
            && (p.text.contains("已完成") || p.text.contains("已经完成"))
            && !p.text.contains("失败")
            && !p.text.contains("超时")
            && !p.text.contains("阻塞");
        !reviewed.contains(&p.source) && !headline && known.missing(p)
    });
    if batch.is_empty() {
        return Ok(false);
    }
    let mut picks = local_picks(&batch, &feed);
    picks.truncate(LIMIT);
    let slots = LIMIT - picks.len();
    let model = model.trim();
    if slots > 0 && batch.len() > picks.len() && !model.is_empty() && model != "local" {
        match select(model, &material(&feed, &batch, &picks, slots)).await {
            Ok(extra) => picks.extend(extra.into_iter().take(slots)),
            Err(_) => {
                crate::logging::warn("Timeline selector unavailable; retaining local results")
            }
        }
    }
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        commit(&file, &feed.current, batch, picks)
    })
    .await?
}

// Interactive repository sessions also carry the canary bit. Only the explicit
// self-dev marker distinguishes those sessions from isolated build probes.
fn public_main_session(session: &Session) -> bool {
    session.parent_id.is_none()
        && !session.is_debug
        && (!session.is_canary || session.testing_build.as_deref() == Some("self-dev"))
}

pub(crate) fn schedule(session: &Session, start: Option<usize>) {
    if !public_main_session(session) {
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
    #[test]
    fn report_model_does_not_enable_progress_requests() -> Result<()> {
        let original: crate::config::Config = toml::from_str("[timeline]\nreport_model='report'")?;
        assert_eq!(original.timeline.report_model.as_deref(), Some("report"));
        assert!(original.timeline.progress_model.is_none());
        let opted_in: crate::config::Config =
            toml::from_str("[timeline]\nreport_model='report'\nprogress_model='selector'")?;
        assert_eq!(
            opted_in.timeline.progress_model.as_deref(),
            Some("selector")
        );
        assert_eq!(opted_in.timeline.report_model.as_deref(), Some("report"));
        Ok(())
    }
    #[tokio::test]
    async fn objective_switch_during_inference_does_not_consume_sources() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("feed.json");
        update(&file, &Input::default(), None)?;
        let batch = passages(&[message("m", "这是一段公开观察。", 10)], "");
        assert!(
            !recover_at(file.clone(), "test", batch, async |_, _| {
                update(
                    &file,
                    &Input {
                        objective: Some("next".into()),
                        ..Default::default()
                    },
                    None,
                )?;
                Ok(vec![(0, "discovery".to_owned())])
            })
            .await?
        );
        let state = read_stored(&file)?;
        assert_eq!(state.feed.current, "next");
        assert!(state.reviewed.is_empty() && state.feed.nodes.is_empty());
        Ok(())
    }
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
        check_public_turn(false).await
    }
    #[tokio::test]
    async fn self_dev_main_turn_is_recorded_once_across_resume() -> Result<()> {
        check_public_turn(true).await
    }
    async fn check_public_turn(self_dev: bool) -> Result<()> {
        let _home = crate::auth::test_sandbox::AuthTestSandbox::new()?;
        let mut agent =
            crate::agent::Agent::new(Arc::new(PublicReply), crate::tool::Registry::empty());
        if self_dev {
            agent.set_canary("self-dev");
        }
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
        assert_eq!(session.is_canary, self_dev);
        assert!(public_main_session(&session));
        let batch = passages(&session.messages, "已复现构建失败。未部署。内部线索");
        assert_eq!(feed.nodes[0].source, batch[0].source);
        recover(id.clone(), batch).await?;
        assert_eq!(load(&id)?.revision, feed.revision);
        Ok(())
    }

    #[test]
    fn self_dev_marker_does_not_admit_debug_workers_or_build_probes() -> Result<()> {
        let _home = crate::auth::test_sandbox::AuthTestSandbox::new()?;
        let mut agent =
            crate::agent::Agent::new(Arc::new(PublicReply), crate::tool::Registry::empty());
        agent.set_canary("self-dev");
        let mut session = Session::load(agent.session_id())?;
        session.is_debug = true;
        assert!(!public_main_session(&session));
        session.is_debug = false;
        session.parent_id = Some("parent".into());
        assert!(!public_main_session(&session));
        session.parent_id = None;
        session.set_canary("build-test");
        assert!(!public_main_session(&session));
        session.testing_build = None;
        assert!(!public_main_session(&session));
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
        let input = material(&Feed::default(), &batch, &[], 5);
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
        messages.push(message("later", "第二轮测试失败。", 30));
        recover(id.into(), passages(&messages, "")).await?;
        let after = load(id)?;
        assert_eq!(after.nodes.len(), 6);
        assert_eq!(after.nodes.last().unwrap().title, "第二轮测试失败。");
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
    #[tokio::test]
    async fn concurrent_empty_selections_survive_reload_and_only_new_sources_are_sent() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("feed.json");
        let calls = std::cell::Cell::new(0);
        let select = async |_: &str, input: &str| -> Result<Vec<(usize, String)>> {
            calls.set(calls.get() + 1);
            let data: serde_json::Value = serde_json::from_str(input)?;
            assert_eq!(data["public"].as_array().unwrap().len(), 1);
            if calls.get() == 2 {
                assert!(input.contains("第二段"));
            }
            tokio::task::yield_now().await;
            Ok(vec![])
        };
        let mut messages = vec![message("a", "第一段公开描述。", 10)];
        let run = || recover_at(file.clone(), "test", passages(&messages, ""), &select);
        let (a, b) = tokio::join!(run(), run());
        assert!(!a? && !b?);
        assert_eq!(calls.get(), 1);
        assert_eq!(read(&file)?.revision, 0);
        update(&file, &Input::default(), None)?;
        let saved = std::fs::read(&file)?;
        assert!(!run().await?);
        assert_eq!(saved, std::fs::read(&file)?);
        messages.push(message("b", "第二段公开描述。", 20));
        recover_at(file, "test", passages(&messages, ""), &select).await?;
        assert_eq!(calls.get(), 2);
        Ok(())
    }
    #[tokio::test]
    async fn auxiliary_selection_cannot_displace_local_failure_or_exceed_quota() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let messages = [
            message("a", "测试失败，已复现。", 1),
            message("b", "复测通过，结果符合预期。", 2),
            message("c", "第一次额外观察。", 3),
            message("d", "第二次额外观察。", 4),
            message("e", "第三次额外观察。", 5),
            message("f", "第四次额外观察。", 6),
        ];
        for fail in [true, false] {
            let path = dir.path().join(format!("{fail}.json"));
            let choose = async |_: &str, input: &str| -> Result<Vec<(usize, String)>> {
                let data: serde_json::Value = serde_json::from_str(input)?;
                assert_eq!(data["remaining"], 3);
                assert_eq!(data["existing"].as_array().unwrap().len(), 2);
                assert_eq!(data["public"][0]["index"], 2);
                if fail {
                    anyhow::bail!("offline");
                }
                Ok((2..6).map(|i| (i, "discovery".into())).collect())
            };
            assert!(recover_at(path.clone(), "test", passages(&messages, ""), choose).await?);
            let feed = read(&path)?;
            assert_eq!(feed.nodes.len(), if fail { 2 } else { 5 });
            assert!(feed.nodes[0].title.starts_with("测试失败"));
            assert!(feed.nodes[1].title.starts_with("复测通过"));
            assert!(
                !recover_at(path, "test", passages(&messages, ""), async |_, _| panic!(
                    "replay invoked selector"
                ))
                .await?
            );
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
    fn public_verdict_requires_a_scoped_explicit_check_key() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("events.json");
        let check = Node {
            kind: "verification".into(),
            title: "Initial run".into(),
            work_id: "check:layout::minutes".into(),
            task_ids: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        mutate_stored(&path, |stored| {
            let feed = &mut stored.feed;
            feed.current = "main".into();
            feed.objectives.push(Objective {
                id: feed.current.clone(),
                tasks: ["a", "b"]
                    .map(|id| Task {
                        id: id.into(),
                        ..Default::default()
                    })
                    .into(),
                ..Default::default()
            });
            feed.write_node_at(check, Change::Create, 10)
        })?;
        let text = "`layout::minutes` 测试失败。";
        let write = |id, text, at| {
            commit(
                &path,
                "main",
                passages(&[message(id, text, at)], ""),
                vec![(0, "verification".into())],
            )
        };
        assert!(write("x", text, 11)?);
        assert!(!write("x", text, 11)?);
        assert!(write("y", "`layout::minutes` 复测通过。", 12)?);
        assert!(write("z", "`layout::hours` 测试通过。", 13)?);
        let mut feed = read(&path)?;
        assert_eq!(feed.nodes.len(), 3);
        assert_eq!(feed.nodes[0].title, "Initial run");
        assert_eq!(feed.nodes[1].task_ids, ["a", "b"]);
        assert_eq!(feed.nodes[1].history[0].task_ids, ["a", "b"]);
        assert!(feed.nodes[2].task_ids.is_empty());
        mutate_stored(&path, |stored| {
            stored.feed.nodes[0].task_ids = vec!["b".into()];
            stored.feed.revision += 1;
            Ok(())
        })?;
        assert!(write("new", "`layout::minutes` 复测通过。", 15)?);
        assert_eq!(read(&path)?.nodes[1].task_ids, ["b"]);
        assert!(check_links(&feed, "layout::minutes", 9).is_none());
        feed.nodes.push(feed.nodes[0].clone());
        assert!(check_links(&feed, "layout::minutes", 14).is_none());
        feed.nodes.pop();
        feed.objectives[0].tasks.pop();
        assert!(check_links(&feed, "layout::minutes", 14).is_none());
        feed.nodes[0].objective_id = "other".into();
        feed.objectives[0].tasks.push(Task {
            id: "b".into(),
            ..Default::default()
        });
        assert!(check_links(&feed, "layout::minutes", 14).is_none());
        Ok(())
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
