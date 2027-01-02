//! Herdr Core or a standalone ConPTY host holds the PTY across server reloads. Never reap its PID as a task.
pub mod native;
#[cfg(test)]
mod recovery_tests;
use super::*;
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
pub struct Shell {
    pub address: String,
    pub cwd: PathBuf,
    pub task: String,
    token: String,
}

fn root() -> Result<PathBuf> {
    let root = crate::storage::jcode_dir()?.join("pty");
    std::fs::create_dir_all(&root)?;
    Ok(root)
}
pub(super) fn pending_receipt(id: &str) -> bool {
    Shell::record(id).is_ok_and(|shell| matches!(shell.receipt_code(), Ok(None)))
}

pub(super) fn owner_here(state: &TaskStatusFile) -> bool {
    state.owner_pid == Some(std::process::id())
        && state.owner_instance.as_deref() == Some(model::process_instance_token())
        && crate::storage::session_owned_elsewhere(&state.session_id).is_none()
}

fn lock(path: &Path) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.try_lock()
        .context("Terminal is handling another request")?;
    Ok(file)
}
async fn hc(args: &[&str]) -> Result<Value> {
    if let Some(token) = args.get(1).and_then(|a| a.strip_prefix("local-")) {
        return native::request(token, args).await;
    }
    let mut cmd = tokio::process::Command::new("hc");
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        cmd.kill_on_drop(true)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await??;
    if args[0] == "get"
        && !out.status.success()
        && serde_json::from_slice::<Value>(&out.stderr)
            .is_ok_and(|e| e["error"]["kind"] == "not_found")
    {
        return Ok(Value::Null);
    }
    ensure!(
        out.status.success(),
        "hc {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}
const HISTORY_LINES: usize = 10_000;

async fn read_screen(address: &str) -> Result<Value> {
    let lines = HISTORY_LINES.to_string();
    hc(&["read", address, "--json", "--lines", &lines]).await
}

impl Shell {
    /// A persistent shell may stay live after its current command has exited.
    pub fn receipt_code(&self) -> Result<Option<i32>> {
        let path = root()?.join(format!("{}.done", self.task));
        match std::fs::read_to_string(path) {
            Ok(receipt) => Ok(Some(
                receipt.lines().next().context("Empty receipt")?.parse()?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub async fn live(&self) -> Result<bool> {
        let t = hc(&["get", &self.address]).await?;
        Ok(t["labels"]["jcode_pty"] == self.token && t["state"] == "live")
    }
    pub(super) fn record(id: &str) -> Result<Self> {
        ensure!(ownership::valid_id(id), "Invalid terminal task");
        let shell: Self =
            serde_json::from_slice(&std::fs::read(root()?.join(format!("{id}.shell")))?)?;
        ensure!(shell.task == id, "Terminal task mismatch");
        Ok(shell)
    }
    async fn launch(cwd: &Path, dir: &Path) -> Result<Self> {
        let driver = dir.join("driver-v1.ps1");
        crate::storage::write_text_secret(&driver, include_str!("terminal.ps1"))?;
        let token = Uuid::new_v4().simple().to_string();
        let herdr = crate::hooks::client_terminal_env()
            .iter()
            .any(|(k, v)| k == "HC_TERMINAL_ID" && !v.is_empty())
            || std::env::var_os("HC_TERMINAL_ID").is_some();
        if !herdr {
            let address = native::launch(&token, cwd, dir).await?;
            return Ok(Self {
                address,
                token,
                cwd: cwd.to_owned(),
                task: String::new(),
            });
        }
        let result = hc(&[
            "run",
            "--bg",
            "--no-parent",
            "--no-notify",
            "--label",
            &format!("jcode_pty={token}"),
            "--cwd",
            cwd.to_str().context("Invalid cwd")?,
            "--",
            "pwsh",
            "-NoLogo",
            "-NoProfile",
            "-File",
            driver.to_str().context("Invalid driver path")?,
            dir.to_str().context("Invalid PTY directory")?,
        ])
        .await?;
        let address = result["address"]
            .as_str()
            .context("Core returned no address")?
            .to_owned();
        Ok(Self {
            address,
            token,
            cwd: cwd.to_owned(),
            task: String::new(),
        })
    }
    // A viewer follows a shell across commands. Its lease must not block the writer.
    fn try_viewer(&self) -> Result<std::fs::File> {
        lock(&root()?.join(format!("{}.viewer", self.token)))
    }
    pub fn claim_viewer(&self) -> Result<std::fs::File> {
        // A concurrent presence check can own the lock very briefly.
        for _ in 0..3 {
            match self.try_viewer() {
                Err(e)
                    if matches!(
                        e.downcast_ref::<std::fs::TryLockError>(),
                        Some(std::fs::TryLockError::WouldBlock)
                    ) =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                other => return other,
            }
        }
        self.try_viewer()
    }
    pub fn viewer_attached(&self) -> Result<bool> {
        match self.try_viewer() {
            Ok(_) => Ok(false),
            Err(e)
                if matches!(
                    e.downcast_ref::<std::fs::TryLockError>(),
                    Some(std::fs::TryLockError::WouldBlock)
                ) =>
            {
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }
    pub fn begin_viewer_open(&self) -> Result<std::fs::File> {
        lock(&root()?.join(format!("{}.opening", self.token)))
            .context("Terminal viewer open already in progress")
    }
    pub fn keep_viewer(&self) -> Result<()> {
        crate::storage::write_text_secret(&root()?.join(format!("{}.keep", self.task)), "keep")?;
        Ok(())
    }
    pub fn viewer_requested(&self) -> Result<bool> {
        Ok(root()?.join(format!("{}.keep", self.task)).try_exists()?)
    }
    fn writer(&self) -> Result<std::fs::File> {
        lock(&root()?.join(format!("{}.lock", self.token)))
            .context("Terminal in use or under manual control")
    }
    pub async fn read(&self) -> Result<String> {
        let _guard = self.writer()?;
        ensure!(!self.private()?, "Output withheld after manual input");
        self.view().await
    }
    /// A snapshot uses only flushed bytes and never exposes the live file path.
    pub async fn capture_snapshot(&self) -> Result<Option<tokio::io::Take<fs::File>>> {
        let _guard = self.writer()?;
        ensure!(!self.private()?, "Output withheld after manual input");
        let path = root()?.join(format!("{}.capture", self.task));
        if !fs::symlink_metadata(&path).await.is_ok_and(|m| m.is_file()) {
            return Ok(None);
        }
        let file = fs::File::open(path).await?;
        let size = file.metadata().await?.len();
        use tokio::io::AsyncReadExt;
        Ok((size > 0 && size <= 100 * 1024 * 1024).then(|| file.take(size)))
    }
    fn private(&self) -> Result<bool> {
        Ok(root()?
            .join(format!("{}.private", self.task))
            .try_exists()?)
    }
    pub async fn view(&self) -> Result<String> {
        ensure!(self.live().await?, "Terminal ended");
        let screen = read_screen(&self.address).await?;
        Ok(excerpt(
            screen["text"].as_str().unwrap_or_default(),
            &self.task,
            false,
        )
        .unwrap_or_default())
    }
    pub async fn input(&self, text: &str) -> Result<()> {
        ensure!(
            !text.contains(['\r', '\n']) && !text.is_empty(),
            "Expected one input line"
        );
        let _guard = self.writer()?;
        ensure!(
            self.live().await? && !root()?.join(format!("{}.done", self.task)).exists(),
            "Terminal task ended"
        );
        hc(&["send", &self.address, "--", text]).await?;
        Ok(())
    }
    async fn retire_if_idle(&self) -> Result<()> {
        let dir = root()?;
        if !dir.join(format!("{}.done", self.task)).try_exists()? {
            return Ok(());
        }
        // A focused manual viewer can still hold its lease while Herdr
        // processes pane.close. A completed command no longer accepts input.
        // Serialize with the next run using the slot lock, not the viewer.
        let slot = std::fs::read_to_string(dir.join(format!("{}.retire", self.task)))?;
        let slot = Uuid::parse_str(&slot)?;
        let _guard = lock(&dir.join(format!("{slot}.lock")))?;
        if Self::latest(&self.task)?.task == self.task && self.live().await? {
            hc(&["kill", &self.address]).await?;
        }
        Ok(())
    }
    pub(super) async fn stop(&self) -> Result<()> {
        let _guard = self.writer()?;
        ensure!(
            !root()?.join(format!("{}.done", self.task)).exists(),
            "Task already finished"
        );
        if self.live().await? {
            hc(&["kill", &self.address]).await?;
        }
        Ok(())
    }
}

/// The OS releases this lease even if the viewer is forcibly closed.
pub struct Manual {
    shell: Shell,
    _lease: std::fs::File,
}
impl Manual {
    pub async fn submit(&self, text: &str) -> Result<()> {
        let s = &self.shell;
        ensure!(!text.contains(['\n', '\r']), "Submit one line at a time");
        ensure!(
            s.live().await? && !root()?.join(format!("{}.done", s.task)).try_exists()?,
            "Task ended"
        );
        crate::storage::write_text_secret(&root()?.join(format!("{}.private", s.task)), "manual")?;
        hc(&["send", &s.address, "--", text]).await?;
        Ok(())
    }
}
impl Shell {
    pub fn latest(initial: &str) -> Result<Self> {
        let initial = Self::record(initial)?;
        let id = std::fs::read_to_string(root()?.join(format!("{}.latest", initial.token)))?;
        let latest = Self::record(&id)?;
        ensure!(latest.token == initial.token, "Terminal has changed");
        Ok(latest)
    }
    pub fn take(&self) -> Result<Manual> {
        let lease = self.writer()?;
        ensure!(
            Self::latest(&self.task)?.task == self.task
                && !root()?.join(format!("{}.done", self.task)).try_exists()?,
            "No running task"
        );
        Ok(Manual {
            shell: self.clone(),
            _lease: lease,
        })
    }
}

fn excerpt(screen: &str, id: &str, done: bool) -> Option<String> {
    let start = format!("JC_BEGIN_{id}");
    let end = format!("JC_END_{id}");
    let body = match screen.rsplit_once(&start) {
        Some((_, body)) => body.strip_prefix('\n').unwrap_or(body),
        None if screen.contains(&end) => {
            return Some(format!(
                "[earlier output truncated]\n{}",
                screen.split_once(&end)?.0
            ));
        }
        None => return None,
    };
    let body = match body.split_once(&end) {
        Some((body, _)) => body.strip_suffix('\n').unwrap_or(body),
        None if done => return None,
        None => body,
    };
    Some(body.to_owned())
}

fn session_slots(dir: &Path, session: &str) -> PathBuf {
    dir.join(Uuid::new_v5(&Uuid::NAMESPACE_OID, session.as_bytes()).to_string())
}

impl BackgroundTaskManager {
    // A worker may have used several working directories. Only retire its
    // latest command in each slot. A resumed session can acquire a new slot.
    pub async fn retire_worker_terminals(&self, session: &str) -> Result<()> {
        let dir = root()?;
        let slots = session_slots(&dir, session);
        if !slots.try_exists()? {
            return Ok(());
        }
        for entry in std::fs::read_dir(slots)? {
            let path = entry?.path();
            // Atomic session storage also keeps the preceding value as .bak.
            // Only the canonical UUID file names the current assignment.
            let Some(slot) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !Uuid::parse_str(slot).is_ok_and(|id| id.to_string() == slot) {
                continue;
            }
            let Ok(id) = std::fs::read_to_string(&path) else {
                continue;
            };
            if !self.owned_by(session, &id).await {
                continue;
            }
            let shell = Shell::record(&id)?;
            // Never recycle a retiring shell for a new assignment. A running
            // command keeps its host until the final screen is persisted.
            crate::storage::write_text_secret(&dir.join(format!("{id}.retire")), slot)?;
            if let Some(status) = self.status(&id).await {
                if status.status == BackgroundTaskStatus::Running {
                    // Detached tasks have no in-process child waiter. Keep polling
                    // even if the worker has gone and nobody requests its output.
                    let manager = self.clone();
                    tokio::spawn(async move {
                        while let Some(result) =
                            manager.wait(&id, Duration::from_secs(3600), false).await
                        {
                            if result.task.status != BackgroundTaskStatus::Running {
                                break;
                            }
                        }
                    });
                } else {
                    shell.retire_if_idle().await?;
                }
            }
        }
        Ok(())
    }

    pub async fn terminal_for(&self, session: &str, id: &str) -> Result<Shell> {
        ensure!(self.owned_by(session, id).await, "No such session task");
        let status = self.status(id).await.context("Missing task")?;
        ensure!(
            status.tool_name == "terminal" && status.status == BackgroundTaskStatus::Running,
            "No running terminal task"
        );
        Shell::record(id)
    }

    pub async fn start_terminal(
        &self,
        session: &str,
        call: &str,
        cwd: &Path,
        command: &str,
        title: String,
        check: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<(Shell, bool)> {
        ensure!(!call.is_empty(), "Terminal requires a call ID");
        let dir = root()?;
        let slot = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("{session}\0{}", cwd.display()).as_bytes(),
        );
        let id = Uuid::new_v5(&slot, call.as_bytes()).simple().to_string();
        let _guard = lock(&dir.join(format!("{slot}.lock")))?;
        let path = dir.join(format!("{slot}.current"));
        if dir.join(format!("{id}.shell")).exists() {
            ensure!(
                self.owned_by(session, &id).await,
                "Lost terminal receipt. Do not repeat the command"
            );
            return Ok((Shell::record(&id)?, false));
        }
        let mut previous = None;
        match std::fs::read_to_string(&path) {
            Ok(last) => {
                let mut shell = Shell::record(&last)?;
                if let Some(status) = self.status(&last).await {
                    ensure!(
                        status.status != BackgroundTaskStatus::Running,
                        "Terminal busy, wait for task {last}"
                    );
                }
                if !dir.join(format!("{last}.retire")).exists() && shell.live().await? {
                    let receipt = std::fs::read_to_string(dir.join(format!("{last}.done")))
                        .context("Previous command outcome unknown. Do not resubmit")?;
                    shell.cwd = PathBuf::from(
                        receipt
                            .split_once('\n')
                            .context("Invalid command receipt")?
                            .1,
                    );
                    previous = Some(shell);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        check(previous.as_ref().map_or(cwd, |s| s.cwd.as_path()))?;
        let created = previous.is_none();
        let mut shell = match previous {
            Some(s) => s,
            None => Shell::launch(cwd, &dir).await?,
        };
        let _input = shell.writer()?;
        shell.task = id.clone();
        let info = BackgroundTaskInfo {
            task_id: id.clone(),
            output_file: self.output_path_for(&id),
            status_file: self.status_path_for(&id),
        };
        crate::storage::write_json_secret(&dir.join(format!("{id}.shell")), &shell)?;
        crate::storage::write_text_secret(&path, &id)?;
        let slots = session_slots(&dir, session);
        std::fs::create_dir_all(&slots)?;
        crate::storage::write_text_secret(&slots.join(slot.to_string()), &id)?;
        crate::storage::write_text_secret(&dir.join(format!("{}.latest", shell.token)), &id)?;
        self.register_detached_task(
            &info,
            "terminal",
            Some(title),
            session,
            0,
            &Utc::now().to_rfc3339(),
            false,
            false,
        )
        .await;
        ensure!(
            self.owned_by(session, &id).await,
            "Could not persist terminal registration"
        );
        crate::storage::write_text_secret(&dir.join(format!("{id}.pending")), command)?;
        if let Err(e) = hc(&["send", &shell.address, &id]).await {
            anyhow::bail!("Dispatch unknown for task {id}, inspect before continuing. {e}");
        }
        Ok((shell, created))
    }

    // Metadata writers wait for a concurrent receipt, then reread the status.
    // Never block a Tokio thread or hold the manager lock while acquiring this.
    pub(super) async fn lock_terminal_update(&self, id: &str) -> Result<Option<std::fs::File>> {
        // Local futures enqueue on progress_updates on their first poll. Do
        // not put an async disk read in front of that ordering guarantee.
        if !ownership::valid_id(id) || self.is_live_task(id) {
            return Ok(None);
        }
        let dir = root()?;
        if !dir.join(format!("{id}.shell")).try_exists()? {
            return Ok(None);
        }
        let path = dir.join(format!("{id}.refresh"));
        tokio::task::spawn_blocking(move || -> Result<_> {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path)?;
            file.lock()?;
            Ok(Some(file))
        })
        .await?
    }

    // Only an attached session can adopt a shell. A directory sweep on a
    // different daemon must never consume the receipt on its own event bus.
    pub async fn resume_session_terminals(&self, session: &str) -> Result<()> {
        let manager = self.clone();
        let sid = session.to_owned();
        let tasks =
            tokio::task::spawn_blocking(move || manager.indexed_detached_tasks(&sid)).await?;
        for task in tasks.into_iter().filter(|s| s.tool_name == "terminal") {
            let id = &task.task_id;
            if let Err(error) = self.adopt_terminal(session, id).await {
                crate::logging::warn(&format!("Cannot resume terminal {id}: {error:#}"));
            }
        }
        Ok(())
    }

    async fn adopt_terminal(&self, session: &str, id: &str) -> Result<()> {
        let Some(guard) = self.lock_terminal_update(id).await? else {
            return Ok(());
        };
        let path = self.status_path_for(id);
        let Some(mut state) = self.read_status_file(&path).await else {
            return Ok(());
        };
        if state.status != BackgroundTaskStatus::Running
            || !state.detached
            || state.tool_name != "terminal"
            || state.session_id != session
            || state.task_id != id
            || crate::storage::session_owned_elsewhere(session).is_some()
        {
            return Ok(());
        }
        Shell::record(id)?;
        if state.owner_pid.is_some_and(|pid| {
            pid != std::process::id() && crate::platform::is_process_running(pid)
        }) {
            // A rolling restart can leave both processes alive. Require a positive transfer.
            let here = crate::storage::active_pids_dir()
                .and_then(|d| std::fs::read_to_string(d.join(session)).ok())
                .and_then(|s| s.trim().parse::<u32>().ok());
            if here != Some(std::process::id()) {
                return Ok(());
            }
        }
        if state.owner_pid != Some(std::process::id())
            || state.owner_instance.as_deref() != Some(model::process_instance_token())
        {
            state.owner_pid = Some(std::process::id());
            state.owner_instance = Some(model::process_instance_token().into());
            Self::replace_status_file(&path, &state).await?;
            if pending_receipt(id) {
                self.arm_elapsed_review("terminal", id);
            }
        }
        self.refresh_locked_terminal(id, &path, &guard).await?;
        Ok(())
    }

    pub(super) async fn refresh_terminal(
        &self,
        status: &TaskStatusFile,
        path: &Path,
    ) -> Result<TaskStatusFile> {
        let id = &status.task_id;
        ensure!(ownership::valid_id(id), "Invalid terminal task");
        let guard = lock(&root()?.join(format!("{id}.refresh")))?;
        self.refresh_locked_terminal(id, path, &guard).await
    }

    pub(super) async fn refresh_locked_terminal(
        &self,
        id: &str,
        path: &Path,
        _guard: &std::fs::File,
    ) -> Result<TaskStatusFile> {
        let shell = Shell::record(id)?;
        let dir = root()?;
        let mut state = self
            .read_status_file(path)
            .await
            .context("Missing terminal status")?;
        if state.status != BackgroundTaskStatus::Running || !owner_here(&state) {
            return Ok(state);
        }
        let receipt = dir.join(format!("{id}.done"));
        let core = match hc(&["get", &shell.address]).await {
            Ok(info) => info,
            Err(_) if receipt.exists() => Value::Null,
            Err(e) => return Err(e),
        };
        let ours = core["labels"]["jcode_pty"] == shell.token;
        if !receipt.exists() && ours && core["state"] == "live" {
            return Ok(state);
        }
        let code = std::fs::read_to_string(receipt)
            .ok()
            .and_then(|s| s.lines().next()?.parse::<i32>().ok());
        let capture = dir.join(format!("{id}.capture"));
        let marker = dir.join(format!("{id}.captured"));
        let file = self.output_path_for(id);
        let private = shell.private()?;
        let captured = code.is_some()
            && !private
            && marker.try_exists()?
            && std::fs::symlink_metadata(&capture)
                .is_ok_and(|m| m.is_file() && m.len() <= 100 * 1024 * 1024);
        let mut text = None;
        // The receipt can precede Core's final screen update. A lost screen
        // must not erase the exit code or expose a replacement terminal.
        for _ in 0..4 {
            if !ours || private || captured {
                break;
            }
            let Ok(screen) = read_screen(&shell.address).await else {
                break;
            };
            text = excerpt(
                screen["text"].as_str().unwrap_or_default(),
                id,
                code.is_some(),
            );
            if text.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        // Keep the staging log until status publication succeeds so retrying a
        // refresh after a failed status write cannot replace it with a screen tail.
        let output = if private || shell.private()? {
            let withheld = "[output withheld after manual input]";
            fs::write(&file, withheld).await?;
            withheld.to_owned()
        } else if captured {
            use tokio::io::AsyncReadExt;
            fs::copy(&capture, &file).await?;
            let mut prefix = Vec::new();
            fs::File::open(&file)
                .await?
                .take(64 * 1024)
                .read_to_end(&mut prefix)
                .await?;
            String::from_utf8_lossy(&prefix).into_owned()
        } else {
            let output = text.unwrap_or_else(|| "[terminal output unavailable]".into());
            fs::write(&file, &output).await?;
            output
        };
        state.exit_code = code;
        state.status = if code == Some(0) {
            BackgroundTaskStatus::Completed
        } else {
            BackgroundTaskStatus::Failed
        };
        if code.is_none() {
            state.wake = false;
        }
        state.error = match code {
            Some(0) => None,
            Some(n) => Some(format!("Command exited with code {n}")),
            None => Some(lost_bash_receipt("Shell exited without a command receipt.")),
        };
        let now = Utc::now();
        state.completed_at = Some(now.to_rfc3339());
        state.duration_secs = Self::status_duration_secs(&state.started_at, now);
        let event = terminal_event_record(state.status.clone(), code, state.error.as_deref());
        push_task_event(&mut state, event);
        Self::replace_status_file(path, &state).await?;
        let _ = fs::remove_file(marker).await;
        let _ = fs::remove_file(capture).await;
        state.publish_completion(file, state.completion_preview(output));
        if dir.join(format!("{id}.retire")).exists()
            && let Err(e) = shell.retire_if_idle().await
        {
            crate::logging::warn(&format!("Retire worker terminal {id}: {e}"));
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_this_command_is_returned() {
        let screen = "old\nJC_BEGIN_17\n中文\n\nJC_END_17\nnext";
        assert_eq!(excerpt(screen, "17", true).unwrap(), "中文\n");
        assert_eq!(excerpt(screen, "18", true), None);
        assert_eq!(excerpt("JC_BEGIN_17\nworking", "17", true), None);
    }

    #[tokio::test]
    #[ignore = "requires local hc, pwsh and disposable JCODE_HOME"]
    async fn worker_exit_preserves_running_command_until_output_saved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let m = BackgroundTaskManager::with_output_dir(dir.path().to_owned());
        let sid = Uuid::new_v4().to_string();
        let (shell, _) = m
            .start_terminal(
                &sid,
                "a",
                dir.path(),
                "$x=Read-Host 'continue'; Write-Output ('saved-'+$x)",
                "worker".into(),
                |_| Ok(()),
            )
            .await?;
        m.retire_worker_terminals(&sid).await?;
        assert!(shell.live().await?);
        shell.input("42").await?;
        tokio::time::timeout(Duration::from_secs(12), async {
            while shell.live().await.unwrap() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await?;
        assert_eq!(
            m.wait(&shell.task, Duration::from_secs(12), false)
                .await
                .unwrap()
                .task
                .exit_code,
            Some(0)
        );
        assert!(m.output(&shell.task).await.unwrap().contains("saved-42"));
        assert!(!shell.live().await?);
        let (idle, created) = m
            .start_terminal(
                &sid,
                "b",
                dir.path(),
                "cmd /c exit 7",
                "fail".into(),
                |_| Ok(()),
            )
            .await?;
        assert!(created);
        assert_eq!(
            m.wait(&idle.task, Duration::from_secs(12), false)
                .await
                .unwrap()
                .task
                .exit_code,
            Some(7)
        );
        m.retire_worker_terminals("another").await?;
        assert!(idle.live().await?);
        m.retire_worker_terminals(&sid).await?;
        assert!(!idle.live().await?);
        for shell in [shell, idle] {
            let _ = hc(&["rm", &shell.address]).await;
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires local hc, pwsh and disposable JCODE_HOME"]
    async fn herdr_reload_and_input() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = || BackgroundTaskManager::with_output_dir(dir.path().to_owned());
        let m = manager();
        let sid = Uuid::new_v4().to_string();
        let cmd = "$x=41; mkdir sub | Out-Null; cd sub; Start-Sleep -Milliseconds 700; cmd /c exit 101; exit $LASTEXITCODE";
        let (first, created) = m
            .start_terminal(&sid, "a", dir.path(), cmd, "test".into(), |_| Ok(()))
            .await?;
        struct Clean(String);
        impl Drop for Clean {
            fn drop(&mut self) {
                for action in ["kill", "rm"] {
                    let _ = std::process::Command::new("hc")
                        .args([action, &self.0])
                        .output();
                }
            }
        }
        let _cleanup = Clean(first.address.clone());
        assert!(created);
        assert_eq!(
            m.start_terminal(&sid, "a", dir.path(), cmd, "test".into(), |_| Ok(()))
                .await?
                .0
                .task,
            first.task
        );
        assert!(
            m.start_terminal(
                &sid,
                "b",
                dir.path(),
                "echo unexpected",
                "test".into(),
                |_| Ok(())
            )
            .await
            .is_err()
        );
        assert!(!m.owned_by("other", &first.task).await);
        drop(m);
        let m = manager();
        let wait = |id: String| {
            let m = &m;
            async move {
                m.wait(&id, Duration::from_secs(12), false)
                    .await
                    .unwrap()
                    .task
            }
        };
        let result = wait(first.task.clone()).await;
        assert_eq!(result.exit_code, Some(101), "{result:?}");
        let (next, created) = m
            .start_terminal(
                &sid,
                "b",
                dir.path(),
                "$n=Read-Host 'number'; Write-Output \"中文=$($x+[int]$n)\"; exit 0",
                "test".into(),
                |cwd| {
                    ensure!(cwd.ends_with("sub"), "lost cwd");
                    Ok(())
                },
            )
            .await?;
        assert!(!created);
        assert_eq!(next.address, first.address);
        next.input("1").await?;
        assert_eq!(wait(next.task.clone()).await.exit_code, Some(0));
        let text = m.output(&next.task).await.unwrap();
        assert!(text.contains("中文=42"), "{text}");
        assert!(first.input("late").await.is_err());
        let (last, _) = m
            .start_terminal(
                &sid,
                "c",
                dir.path(),
                "Start-Sleep 60",
                "cancel".into(),
                |_| Ok(()),
            )
            .await?;
        let lease = last.take()?;
        assert!(last.take().is_err());
        assert!(last.input("late").await.is_err());
        assert!(last.read().await.is_err());
        assert!(last.stop().await.is_err());
        drop(lease);
        assert!(m.cancel(&last.task).await?);
        assert!(!last.live().await?);
        let (replacement, created) = m
            .start_terminal(
                &sid,
                "d",
                dir.path(),
                "Start-Sleep 60",
                "lost".into(),
                |_| Ok(()),
            )
            .await?;
        let _replacement = Clean(replacement.address.clone());
        assert!(created);
        assert_ne!(last.address, replacement.address);
        hc(&["kill", &replacement.address]).await?;
        hc(&["rm", &replacement.address]).await?;
        let lost = wait(replacement.task.clone()).await;
        assert!(lost.outcome_unknown(), "{lost:?}");
        Ok(())
    }
}
