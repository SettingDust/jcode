//! Sparse, half-open windows aligned to the first sample of a four-hour cycle.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::storage;

const HISTORY: usize = 256;
const TEXT_BYTES: usize = 4096;
const INPUT_BYTES: usize = 16384;
const LEVELS: [u32; 3] = [15, 60, 240];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub id: String,
    pub minutes: u32,
    pub start: i64,
    pub end: i64,
    pub text: String,
    pub model: String,
    #[serde(flatten)]
    pub summary: Summary,
    #[serde(default, rename = "nodeIds")]
    pub node_ids: Vec<String>,
    #[serde(default, rename = "childReportIds")]
    pub child_report_ids: Vec<String>,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Summary {
    pub progress: Vec<String>,
    pub uncertainties: Vec<String>,
    pub user_actions: Vec<String>,
    pub next: Vec<String>,
}
impl Summary {
    pub fn groups(&self) -> [(&'static str, &[String]); 4] {
        [
            ("进展", &self.progress),
            ("仍待确认", &self.uncertainties),
            ("需要你", &self.user_actions),
            ("下一步", &self.next),
        ]
    }
    fn parse(text: &str) -> Option<Self> {
        let text = text
            .trim()
            .trim_start_matches("```json")
            .trim_matches('`')
            .trim();
        let mut summary: Self = serde_json::from_str(text).ok()?;
        for group in [
            &mut summary.progress,
            &mut summary.uncertainties,
            &mut summary.user_actions,
            &mut summary.next,
        ] {
            group.retain(|v| !v.trim().is_empty());
            group.truncate(3);
            for v in group {
                *v = v.split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
        (!summary.progress.is_empty()).then_some(summary)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Window {
    start: i64,
    input: String,
    #[serde(default)]
    sources: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    history: Vec<Report>,
    pending: [Window; 3],
    last_sample: Option<(i64, String)>,
    #[serde(default)]
    through: u64,
}

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn path_for(root: &Path, session: &str) -> Result<PathBuf> {
    ensure!(!session.trim().is_empty(), "empty timeline session");
    Ok(root
        .join("timeline_reports")
        .join(format!("{}.json", digest(session))))
}

fn model_path(root: &Path, session: &str) -> Result<PathBuf> {
    Ok(path_for(root, session)?.with_extension("model.json"))
}

pub fn load_model(session: &str) -> Result<String> {
    read_or_default(&model_path(&storage::jcode_dir()?, session)?)
}

pub fn save_model(session: &str, model: &str) -> Result<()> {
    let path = model_path(&storage::jcode_dir()?, session)?;
    storage::ensure_dir(path.parent().unwrap())?;
    storage::write_json_secret(&path, model.trim())
}

fn read_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if path.try_exists()? {
        storage::read_json(path)
    } else {
        Ok(T::default())
    }
}

fn read(path: &Path) -> Result<State> {
    read_or_default(path)
}

pub fn load(session: &str) -> Result<Vec<Report>> {
    Ok(read(&path_for(&storage::jcode_dir()?, session)?)?.history)
}

pub fn next_due(session: &str) -> Result<Option<i64>> {
    let state = read(&path_for(&storage::jcode_dir()?, session)?)?;
    Ok(state
        .pending
        .iter()
        .zip(LEVELS)
        .filter(|(w, _)| !w.input.is_empty())
        .map(|(w, minutes)| w.start.saturating_add(i64::from(minutes) * 60))
        .min())
}

// Retain recent material at UTF-8 boundaries, including when one sample is huge.
fn tail(value: &str, limit: usize) -> &str {
    let mut offset = value.len().saturating_sub(limit);
    while !value.is_char_boundary(offset) {
        offset += 1;
    }
    &value[offset..]
}

impl Window {
    fn append(&mut self, value: &str) {
        if !self.input.is_empty() {
            self.input.push('\n');
        }
        self.input.push_str(tail(value, INPUT_BYTES));
        self.input = tail(&self.input, INPUT_BYTES).to_owned();
    }
}

async fn summarize(model: &str, minutes: u32, input: &str) -> (String, String, Summary) {
    let label = if model.is_empty() {
        "local".to_owned()
    } else {
        let result = tokio::time::timeout(
            Duration::from_secs(60),
            crate::timeline_model::summarize(model, minutes, input),
        )
        .await;
        if let Ok(Ok(text)) = result
            && text.len() <= TEXT_BYTES
            && let Some(summary) = Summary::parse(&crate::message::redact_secrets(&text))
        {
            return (
                summary
                    .groups()
                    .into_iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(name, v)| format!("{name} · {}", v.join("\n")))
                    .collect::<Vec<_>>()
                    .join("\n"),
                tail(model, 256).to_owned(),
                summary,
            );
        }
        format!("local (fallback: {})", tail(model, 256))
    };
    let mut lines = input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    lines.dedup();
    let text = tail(&lines.join("\n"), TEXT_BYTES).to_owned();
    let progress = text.lines().rev().take(3).map(str::to_owned).collect();
    (
        text,
        label,
        Summary {
            progress,
            ..Default::default()
        },
    )
}

impl State {
    async fn advance(&mut self, now: i64, material: &str, model: &str) -> Result<bool> {
        self.advance_with_source(now, material, model, None).await
    }

    async fn advance_with_source(
        &mut self,
        now: i64,
        material: &str,
        model: &str,
        source: Option<String>,
    ) -> Result<bool> {
        ensure!(
            (0..=i64::MAX - 14400).contains(&now),
            "invalid timeline timestamp"
        );
        let mut changed = false;
        // A closed child can immediately make its parent due on the same tick.
        for (level, minutes) in LEVELS.into_iter().enumerate() {
            let window = &self.pending[level];
            let end = window.start + i64::from(minutes) * 60;
            if window.input.is_empty() || end > now {
                continue;
            }
            let Window {
                start,
                input,
                sources,
            } = std::mem::take(&mut self.pending[level]);
            let (text, model, summary) = summarize(model, minutes, &input).await;
            let id = format!("r{minutes}-{start}");
            if level + 1 < LEVELS.len() {
                let parent = &mut self.pending[level + 1];
                parent.append(&text);
                parent.sources.push(id.clone());
            }
            self.history.push(Report {
                id,
                summary,
                node_ids: if level == 0 { sources.clone() } else { vec![] },
                child_report_ids: if level > 0 { sources } else { vec![] },
                minutes,
                start,
                end,
                text,
                model,
            });
            changed = true;
        }
        let excess = self.history.len().saturating_sub(HISTORY);
        self.history.drain(..excess);
        let material = material.trim();
        if material.is_empty() {
            return Ok(changed);
        }
        let signature = digest(material);
        if self
            .last_sample
            .as_ref()
            .is_some_and(|(time, hash)| now < *time || (now == *time && hash == &signature))
            || self.history.last().is_some_and(|report| now < report.end)
        {
            return Ok(changed);
        }
        let anchor = if self.pending.iter().all(|window| window.input.is_empty()) {
            now
        } else {
            self.pending[2].start
        };
        for (window, minutes) in self.pending.iter_mut().zip(LEVELS) {
            let width = i64::from(minutes) * 60;
            window.start = now - (now - anchor) % width;
        }
        let leaf = &mut self.pending[0];
        leaf.append(material);
        if let Some(key) = source {
            if !leaf.sources.contains(&key) {
                leaf.sources.push(key);
            }
        }
        self.last_sample = Some((now, signature));
        Ok(true)
    }
}

// Lock a stable sibling because the JSON file is atomically replaced on save.
pub(crate) async fn acquire(path: &Path) -> Result<File> {
    let lock = path.with_extension("lock");
    let file = tokio::task::spawn_blocking(move || -> Result<File> {
        storage::ensure_dir(lock.parent().unwrap())?;
        Ok(File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock)?)
    })
    .await??;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

impl State {
    async fn ingest(
        &mut self,
        feed: &crate::timeline_feed::Feed,
        now: i64,
        model: &str,
    ) -> Result<bool> {
        let mut changed = false;
        // A delayed tick can span multiple versions of one work item.
        let mut changes: Vec<_> = feed
            .nodes
            .iter()
            .flat_map(|n| n.history.iter().chain(std::iter::once(n)))
            .filter(|n| n.seq > self.through && n.at <= now)
            .collect();
        changes.sort_by_key(|n| n.seq);
        changes.dedup_by_key(|n| n.seq);
        for n in changes {
            let goal = feed
                .objectives
                .iter()
                .find(|o| o.id == n.objective_id)
                .map(|o| o.title.as_str())
                .unwrap_or_default();
            let status = match n.status.as_str() {
                "completed" => "已完成",
                "failed" => "失败",
                "cancelled" => "已取消",
                "blocked" => "受阻",
                "needs_user" => "需要你",
                "needs_review" => "待确认",
                "in_progress" => "进行中",
                "waiting" => "等待中",
                _ => "",
            };
            let text = [n.title.as_str(), status, n.description().as_str(), goal]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            self.advance_with_source(n.at, &text, model, Some(n.source_key()))
                .await?;
            self.through = n.seq;
            changed = true;
        }
        Ok(self.advance(now, "", model).await? || changed)
    }
}
pub async fn tick_feed(session: &str) -> Result<Vec<Report>> {
    let path = path_for(&storage::jcode_dir()?, session)?;
    let guard = acquire(&path).await?;
    let source = path.clone();
    let key = session.to_owned();
    let (mut state, feed, setting) = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((
            read(&source)?,
            crate::timeline_feed::load(&key)?,
            load_model(&key)?,
        ))
    })
    .await??;
    let model = match setting.as_str() {
        "local" => String::new(),
        "" => crate::config::config()
            .timeline
            .report_model
            .clone()
            .unwrap_or_default(),
        _ => setting,
    };
    if !state
        .ingest(&feed, chrono::Utc::now().timestamp(), &model)
        .await?
    {
        return Ok(state.history);
    }
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        storage::write_json_secret(&path, &state)?;
        Ok(state.history)
    })
    .await?
}
#[cfg(test)]
async fn tick_at(path: PathBuf, now: i64, material: &str, model: &str) -> Result<Vec<Report>> {
    let guard = acquire(&path).await?;
    let source = path.clone();
    let mut state = tokio::task::spawn_blocking(move || read(&source)).await??;
    if !state.advance(now, material, model.trim()).await? {
        return Ok(state.history);
    }
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        storage::write_json_secret(&path, &state)?;
        Ok(state.history)
    })
    .await?
}

// Keep one timer per active session, even with no attached sidebar.
pub fn schedule(session: &str) {
    use std::{
        collections::HashMap,
        sync::{LazyLock, Mutex},
    };
    use tokio::sync::mpsc;
    static ACTIVE: LazyLock<Mutex<HashMap<String, mpsc::Sender<()>>>> =
        LazyLock::new(Default::default);
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let key = session.to_owned();
    let (tx, mut rx) = mpsc::channel(1);
    let mut jobs = ACTIVE.lock().unwrap();
    if let Some(job) = jobs.get(session)
        && !job.is_closed()
    {
        let _ = job.try_send(());
        return;
    }
    jobs.insert(key.clone(), tx);
    runtime.spawn(async move {
        loop {
            let due = match tick_feed(&key).await {
                Ok(_) => next_due(&key).ok().flatten(),
                Err(e) => {
                    crate::logging::warn(&format!("Timeline report: {e}"));
                    None
                }
            };
            if let Some(due) = due {
                let seconds = (due - chrono::Utc::now().timestamp()).max(1) as u64;
                let _ = tokio::time::timeout(Duration::from_secs(seconds), rx.recv()).await;
            } else {
                let mut jobs = ACTIVE.lock().unwrap();
                if rx.try_recv().is_err() {
                    jobs.remove(&key);
                    break;
                }
            }
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_and_legacy_storage() -> Result<()> {
        let mut r: Report = serde_json::from_str(
            r#"{"id":"r","minutes":15,"start":1,"end":901,"text":"原文","model":"local"}"#,
        )?;
        assert!(r.summary.progress.is_empty());
        r.summary =
            Summary::parse(r#"{"progress":[" ","已提交，未部署"],"userActions":["选择窗口"]}"#)
                .unwrap();
        let value = serde_json::to_value(r)?;
        assert_eq!(value["progress"][0], "已提交，未部署");
        assert_eq!(value["userActions"][0], "选择窗口");
        assert!(Summary::parse("{} ").is_none());
        Ok(())
    }
    #[tokio::test]
    async fn delayed_tick_keeps_recovery_out_of_the_failure_window() -> Result<()> {
        use crate::timeline_feed::{Feed, Node};
        let mut state = State::default();
        let first = Node {
            id: "n1".into(),
            seq: 1,
            at: 20,
            title: "失败".into(),
            ..Default::default()
        };
        let second = Node {
            id: "n1".into(),
            seq: 2,
            at: 920,
            title: "通过".into(),
            history: vec![first],
            ..Default::default()
        };
        let feed = Feed {
            nodes: vec![second],
            ..Default::default()
        };
        state.ingest(&feed, 1820, "").await?;
        assert_eq!(state.history[0].summary.progress, ["失败"]);
        assert_eq!(state.history[1].summary.progress, ["通过"]);
        assert_eq!(state.history[0].node_ids, ["n1@1"]);
        assert_eq!(
            feed.source(&state.history[0].node_ids[0]).unwrap().title,
            "失败"
        );
        assert!(feed.source("n1@3").is_none());
        assert_eq!(state.history[1].node_ids, ["n1@2"]);
        Ok(())
    }
    #[tokio::test]
    async fn reconnect_replays_only_new_public_nodes() -> Result<()> {
        let mut state = State::default();
        let mut feed = crate::timeline_feed::Feed::default();
        feed.nodes.push(crate::timeline_feed::Node {
            id: "n1".into(),
            seq: 1,
            at: 20,
            title: "验证通过".into(),
            ..Default::default()
        });
        state.ingest(&feed, 20, "").await?;
        let mut state: State = serde_json::from_str(&serde_json::to_string(&state)?)?;
        state.ingest(&feed, 920, "").await?;
        assert!(!state.ingest(&feed, 1820, "").await?);
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].node_ids, ["n1@1"]);
        assert_eq!(state.history[0].summary.progress, ["验证通过"]);
        Ok(())
    }
    #[tokio::test]
    async fn late_and_duplicate_nodes_only_advance_the_cursor() -> Result<()> {
        let mut state = State::default();
        let mut feed = crate::timeline_feed::Feed::default();
        let node = |seq, at, title: &str| crate::timeline_feed::Node {
            id: format!("n{seq}"),
            seq,
            at,
            title: title.into(),
            ..Default::default()
        };
        feed.nodes
            .extend([node(1, 20, "first"), node(2, 980, "current")]);
        state.ingest(&feed, 980, "").await?;
        let closed = serde_json::to_string(&state.history)?;
        feed.nodes.extend([
            node(3, 800, "closed window"),
            node(4, 950, "late"),
            node(5, 980, "current"),
        ]);
        assert!(state.ingest(&feed, 990, "").await?);
        assert_eq!(state.through, 5);
        assert!(!state.ingest(&feed, 990, "").await?);
        assert_eq!(serde_json::to_string(&state.history)?, closed);
        assert_eq!(state.pending[0].input, "current");
        assert_eq!(state.pending[0].sources, ["n2@2"]);

        feed.nodes.push(node(6, 980, "distinct"));
        state.ingest(&feed, 1820, "").await?;
        assert_eq!(state.history.len(), 2);
        assert_eq!(state.history[0].node_ids, ["n1@1"]);
        assert_eq!(state.history[1].node_ids, ["n2@2", "n6@6"]);
        Ok(())
    }
    #[tokio::test]
    async fn aligned_rollups_include_each_child_once() -> Result<()> {
        let mut state = State::default();
        for i in 0..16 {
            state
                .advance(71 + 900 * i, &format!("sample-{i}"), "")
                .await?;
        }
        state.advance(71 + 14400, "", "").await?;
        assert_eq!(state.history.len(), 21);
        assert!(state.history.windows(2).all(|w| w[0].end <= w[1].end));
        let hour = &state.history[4];
        assert_eq!((hour.minutes, hour.start, hour.end), (60, 71, 3671));
        assert_eq!(hour.text, "sample-0\nsample-1\nsample-2\nsample-3");
        let full = &state.history[20];
        assert_eq!(full.id, "r240-71");
        assert_eq!(hour.child_report_ids.len(), 4);
        assert_eq!(full.child_report_ids[0], hour.id);
        assert_eq!(
            full.text,
            (0..16)
                .map(|i| format!("sample-{i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        Ok(())
    }

    #[tokio::test]
    async fn restart_after_idle_skips_empty_windows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = path_for(dir.path(), "../A")?;
        let other = path_for(dir.path(), "../a")?;
        assert_eq!(path.parent().unwrap(), dir.path().join("timeline_reports"));
        assert!(tick_at(path.clone(), 0, "", "").await?.is_empty());
        assert!(!path.exists());
        let pref = model_path(dir.path(), "../A")?;
        assert_eq!(read_or_default::<String>(&pref)?, "");
        storage::write_json_secret(&pref, "chosen")?;
        assert_eq!(
            read_or_default::<String>(&model_path(dir.path(), "../a")?)?,
            ""
        );
        tick_at(path.clone(), 80, "活动", "").await?;
        assert!(tick_at(path.clone(), 979, "", "").await?.is_empty());
        let (a, b) = tokio::join!(
            tick_at(path.clone(), 90000, "new", ""),
            tick_at(path.clone(), 90000, "new", "")
        );
        assert_eq!(a?.len(), 3);
        assert_eq!(b?.len(), 3);
        let history = tick_at(path.clone(), 90900, "", "").await?;
        assert_eq!(
            history.iter().map(|r| r.end).collect::<Vec<_>>(),
            [980, 3680, 14480, 90900]
        );
        assert_eq!(history[3].text, "new");
        assert_eq!(history[3].start, 90000);
        assert_eq!(read(&path)?.history.len(), 4);
        assert_eq!(read_or_default::<String>(&pref)?, "chosen");
        assert!(read(&other)?.history.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn bounded_utf8_history() -> Result<()> {
        let mut state = State::default();
        state.advance(0, &"界".repeat(INPUT_BYTES), "").await?;
        assert!(state.pending[0].input.len() <= INPUT_BYTES);
        for i in 1..=300 {
            state.advance(i * 900, "next", "").await?;
            assert!(state.history.last().unwrap().text.len() <= TEXT_BYTES);
        }
        assert_eq!(state.history.len(), HISTORY);
        Ok(())
    }
}
