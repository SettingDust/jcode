//! Project-local mirror of public objectives. Never queue chat or tool transcripts.
mod project;
mod sync;
#[cfg(test)]
mod tests;
use crate::{storage, timeline_feed};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};

fn key(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}
fn enabled(name: &str) -> bool {
    !matches!(std::env::var(name).as_deref(), Ok("0" | "false" | "off"))
}
fn directory(cwd: &Path) -> Result<PathBuf> {
    ensure!(cwd.is_absolute(), "missing project path");
    Ok(storage::jcode_dir()?
        .join("beads-sync")
        .join(key(cwd.to_str().context("invalid cwd")?)))
}

fn bd(cwd: &Path, args: &[&str]) -> Result<String> {
    // Don't let a server's current project override the session's checkout.
    let mut cmd = tokio::process::Command::new("bd");
    cmd.current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env_remove("BEADS_DIR")
        .env_remove("BEADS_DB")
        .env_remove("BEADS_WORKING_DIR")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("BEADS_NO_UPDATE_CHECK", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let timeout = if args.first() == Some(&"init") {
        180
    } else {
        60
    };
    let out = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(timeout), cmd.output()).await
        })??;
    ensure!(out.status.success(), "bd {} exited {}", args[0], out.status);
    Ok(String::from_utf8(out.stdout)?)
}

#[derive(Serialize, Deserialize)]
struct Job {
    session: String,
    revision: u64,
    goal: timeline_feed::Objective,
    nodes: Vec<timeline_feed::Node>,
}
impl Job {
    fn from_feed(session: &str, feed: timeline_feed::Feed) -> Option<Self> {
        let mut goal = feed.objective()?.clone();
        let mut nodes: Vec<_> = feed
            .nodes
            .into_iter()
            .filter(|n| {
                n.objective_id == goal.id
                    && matches!(
                        n.kind.as_str(),
                        "decision" | "verification" | "result" | "discovery"
                    )
            })
            .collect();
        if goal.tasks.is_empty() && nodes.is_empty() {
            return None;
        }
        if goal.title.trim().is_empty() || goal.title == "当前目标" {
            goal.title = goal
                .tasks
                .first()
                .map(|task| task.title.clone())
                .or_else(|| nodes.first().map(|node| node.title.clone()))?;
        }
        for n in &mut nodes {
            n.history.clear();
        }
        Some(Self {
            session: session.into(),
            revision: feed.revision,
            goal,
            nodes,
        })
    }
}

static DELEGATED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
static SESSION_DIRS: LazyLock<Mutex<std::collections::HashMap<String, PathBuf>>> =
    LazyLock::new(Default::default);
pub(crate) fn prepare(session: &str, cwd: &Path) {
    if cfg!(test) || !enabled("JCODE_BEADS") {
        return;
    }
    let changed = SESSION_DIRS
        .lock()
        .unwrap()
        .insert(session.into(), cwd.into())
        .as_deref()
        != Some(cwd);
    if changed && cwd.is_absolute() {
        let _ = context(cwd);
    }
}
pub(crate) fn workers_changed(session: &str) {
    let path = SESSION_DIRS.lock().unwrap().get(session).cloned();
    if let Some(path) = path {
        schedule(&path, session);
    }
}
pub(crate) fn schedule(cwd: &Path, session: &str) {
    if cfg!(test) || !enabled("JCODE_BEADS") || !cwd.is_absolute() {
        return;
    }
    SESSION_DIRS
        .lock()
        .unwrap()
        .insert(session.into(), cwd.into());
    let enqueue = || -> Result<()> {
        let Some(job) = Job::from_feed(session, timeline_feed::load(session)?) else {
            return Ok(());
        };
        {
            // The parent already mirrors the delegated lane as child issues.
            let mut delegated = DELEGATED.lock().unwrap();
            if delegated.contains(session) {
                return Ok(());
            }
            delegated.extend(
                job.goal
                    .tasks
                    .iter()
                    .filter(|task| task.owner.starts_with("session_"))
                    .map(|task| task.owner.clone()),
            );
        }
        let dir = directory(cwd)?;
        fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{}-{:020}.json", key(session), job.revision));
        storage::write_json_secret(&file, &job)?;
        start(cwd, &dir);
        Ok(())
    };
    if let Err(err) = enqueue() {
        crate::logging::warn(&format!("[beads] queue: {err}"));
    }
}

static RUNNING: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
/// Only a one-shot CLI process needs to keep its background writer alive.
/// The queue is durable, so a failed or slow CLI cannot hold exit indefinitely.
pub async fn finish_run(session: &str) {
    let Some(cwd) = SESSION_DIRS.lock().unwrap().get(session).cloned() else {
        return;
    };
    let Ok(dir) = directory(&cwd) else { return };
    let _ = tokio::time::timeout(Duration::from_secs(90), async {
        while RUNNING.lock().unwrap().contains(&dir)
            && pending(&dir).is_ok_and(|jobs| !jobs.is_empty())
        {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await;
}

fn start(cwd: &Path, dir: &Path) {
    if !RUNNING.lock().unwrap().insert(dir.to_owned()) {
        return;
    }
    let (path, queue) = (cwd.to_owned(), dir.to_owned());
    if std::thread::Builder::new()
        .name("beads-sync".into())
        .spawn(move || {
            loop {
                let result = drain(&path, &queue);
                let mut running = RUNNING.lock().unwrap();
                if let Err(e) = result {
                    crate::logging::warn(&format!("[beads] sync deferred: {e}"));
                } else if pending(&queue).is_ok_and(|v| !v.is_empty()) {
                    continue;
                }
                running.remove(&queue);
                break;
            }
        })
        .is_err()
    {
        RUNNING.lock().unwrap().remove(dir);
    }
}
fn pending(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|x| x == "json") {
                files.push(path)
            }
        }
    }
    files.sort();
    Ok(files)
}
fn drain(cwd: &Path, dir: &Path) -> Result<()> {
    let jobs = pending(dir)?;
    let Some(root) = project::resolve(cwd, !jobs.is_empty() && enabled("JCODE_BEADS_AUTO_INIT"))?
    else {
        for path in jobs {
            fs::remove_file(path)?;
        }
        return Ok(());
    };
    fs::create_dir_all(dir)?;
    let lock_dir = directory(&root)?;
    fs::create_dir_all(&lock_dir)?;
    let guard = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_dir.join("sync.lock"))?;
    guard.lock()?;
    // Each revision is a full snapshot. Collapse bursts, retaining switched goals.
    let mut latest = std::collections::BTreeMap::new();
    for file in &jobs {
        if !file.exists() {
            continue;
        }
        let j: Job = serde_json::from_slice(&fs::read(file)?)?;
        latest.insert((j.session.clone(), j.goal.id.clone()), j);
    }
    let mut ordered: Vec<_> = latest.into_values().collect();
    ordered.sort_by_key(|j| j.revision);
    let mut issues = sync::list(&root)?;
    for job in ordered {
        sync::apply(&root, cwd, &job, &mut issues)?;
    }
    if !jobs.is_empty() {
        issues = sync::list(&root)?;
    }
    let text = sync::summary(&issues);
    storage::write_text_secret(&dir.join("context.txt"), &text)?;
    for file in jobs {
        if file.exists() {
            fs::remove_file(file)?;
        }
    }
    Ok(())
}

pub(crate) fn context(cwd: &Path) -> String {
    if cfg!(test) || !enabled("JCODE_BEADS") {
        return String::new();
    }
    let Ok(dir) = directory(cwd) else {
        return String::new();
    };
    let cache = dir.join("context.txt");
    if fs::metadata(&cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_none_or(|age| age > Duration::from_secs(60))
        || pending(&dir).is_ok_and(|jobs| !jobs.is_empty())
    {
        start(cwd, &dir);
    }
    if enabled("JCODE_BEADS_CONTEXT") {
        fs::read_to_string(cache).unwrap_or_default()
    } else {
        String::new()
    }
}
