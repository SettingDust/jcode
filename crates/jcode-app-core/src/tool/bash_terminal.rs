//! A negotiated reverse-worker RPC owns the shell and its pipes until exit.
//! Never hand a still-running command to the device's background manager.
use super::{MAX_OUTPUT_LEN, ToolOutput, command_receipt, truncate_str};
#[cfg(unix)]
use crate::tool::remote_exec::RequestGroup;
use anyhow::Result;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::{Duration, Instant, timeout, timeout_at};

use super::output_spill::{MAX_FILE, create_log};
use tokio::io::AsyncWriteExt;

// Per pipe: retain a bounded raw prefix even if the disk becomes unavailable.
pub(super) struct Capture {
    prefix: Vec<u8>,
    allowed: bool,
    log: Option<(std::path::PathBuf, tokio::fs::File)>,
    saved: usize,
    capped: bool,
    failed: bool,
}

impl Capture {
    pub(super) fn new(allow_spill: bool) -> Self {
        Self {
            prefix: Vec::new(),
            allowed: allow_spill,
            log: None,
            saved: 0,
            capped: false,
            failed: false,
        }
    }

    pub(super) fn prefix(&self) -> &[u8] {
        &self.prefix
    }

    async fn save(&mut self, bytes: &[u8]) {
        if !self.allowed || self.failed || self.capped {
            return;
        }
        // Cancellation during a write must not produce a complete-file claim.
        self.failed = true;
        if self.log.is_none() {
            let Ok(Ok((path, file))) = tokio::task::spawn_blocking(create_log).await else {
                return;
            };
            self.log = Some((path, tokio::fs::File::from_std(file)));
        }
        let Some((_, file)) = self.log.as_mut() else {
            return;
        };
        for data in [
            if self.saved == 0 {
                self.prefix.as_slice()
            } else {
                &[]
            },
            bytes,
        ] {
            let n = data.len().min(MAX_FILE - self.saved);
            if file.write_all(&data[..n]).await.is_err() {
                return;
            }
            self.saved += n;
            if n < data.len() {
                self.capped = true;
                break;
            }
        }
        self.failed = false;
    }

    pub(super) async fn push(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(MAX_OUTPUT_LEN + 1 - self.prefix.len());
        self.prefix.extend_from_slice(&bytes[..n]);
        if self.prefix.len() > MAX_OUTPUT_LEN {
            self.save(&bytes[n..]).await;
        }
    }

    pub(super) async fn into_parts(
        mut self,
    ) -> (Vec<u8>, Option<std::path::PathBuf>, Option<String>) {
        let mut path = None;
        if let Some((name, mut file)) = self.log.take() {
            self.failed |= file.flush().await.is_err();
            drop(file);
            if self.failed {
                let _ = tokio::fs::remove_file(name).await;
            } else {
                path = Some(name);
            }
        }
        let note = if self.failed {
            Some("Output truncated: could not save log".to_owned())
        } else if self.capped {
            Some(format!("file truncated at {MAX_FILE} bytes"))
        } else if !self.allowed && self.prefix.len() > MAX_OUTPUT_LEN {
            Some("Output truncated".to_owned())
        } else {
            None
        };
        (self.prefix, path, note)
    }
    // The combined preview can overflow even when neither stream alone does.
    pub(super) async fn finish(&mut self, label: &str, truncated: bool, remote: bool) -> String {
        if !self.allowed
            || self.prefix.is_empty()
            || (!truncated && self.log.is_none() && !self.failed)
        {
            return String::new();
        }
        if self.log.is_none() {
            self.save(&[]).await;
        }
        let (_, path, note) = std::mem::replace(self, Self::new(false)).into_parts().await;
        if let Some(path) = path {
            let scope = if remote {
                " (readable only on the execution device)"
            } else {
                ""
            };
            let limit = note.map(|msg| format!(" ({msg})")).unwrap_or_default();
            return format!("\n{label} log{scope}{limit}: {}", path.display());
        }
        format!("\nCould not save {label} log. Output truncated.")
    }
}

async fn capture(mut pipe: impl AsyncRead + Unpin, stream: &mut Capture) -> std::io::Result<()> {
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        stream.push(&buf[..n]).await;
    }
}
enum End {
    Exit(Option<i32>),
    TimedOut,
    Unknown,
}

#[cfg(unix)]
async fn execute(
    mut command: tokio::process::Command,
    deadline: Instant,
    stdout: &mut Capture,
    stderr: &mut Capture,
) -> Result<End> {
    let mut group = RequestGroup(Some(command.spawn()?));
    let end = async {
        let Some(child) = group.0.as_mut() else {
            return End::Unknown;
        };
        let (Some(pid), Some(out), Some(err)) =
            (child.id(), child.stdout.take(), child.stderr.take())
        else {
            return End::Unknown;
        };
        // Drain first. The unreaped group leader pins its PID even if a
        // descendant keeps a pipe open after the shell exits.
        let complete = async {
            tokio::try_join!(capture(out, stdout), capture(err, stderr))?;
            child.wait().await
        };
        tokio::pin!(complete);
        match timeout_at(deadline, &mut complete).await {
            Ok(Ok(status)) => End::Exit(status.code()),
            Ok(Err(_)) => End::Unknown,
            Err(_) => {
                let killed = jcode_sys::kill_group(pid as i32, libc::SIGKILL).is_ok();
                if !killed {
                    // Still target the unreaped shell, but don't infer that
                    // its descendants stopped from the leader's status.
                    if let Err(error) = jcode_sys::kill(pid as i32, libc::SIGKILL)
                        && error.raw_os_error() != Some(libc::ESRCH)
                    {
                        crate::logging::warn("Could not terminate timed-out Bash leader");
                    }
                }
                // Keep the same readers and wait future: a sent signal alone
                // is not proof of termination. Bound settlement independently.
                let stopped = timeout(Duration::from_secs(5), complete).await;
                if killed && matches!(stopped, Ok(Ok(_))) {
                    End::TimedOut
                } else {
                    End::Unknown
                }
            }
        }
    }
    .await;
    drop(group);
    Ok(end)
}

#[cfg(windows)]
async fn execute(
    mut command: tokio::process::Command,
    deadline: Instant,
    stdout: &mut Capture,
    stderr: &mut Capture,
) -> Result<End> {
    use jcode_sys::windows_job::CommandJob;
    use tokio::process::{ChildStderr, ChildStdout};
    use tokio::time::sleep;

    // The reverse worker has no stdin protocol. Preserve cmd.exe's raw
    // command line, environment and working directory when converting.
    command.stdin(std::process::Stdio::null());
    let (job, mut child) = CommandJob::spawn(command.into_std())?;
    // Once resumed, any loss of evidence must be unknown, not a preflight
    // error that would let an agent execute the command again.
    let complete = async {
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(std::io::Error::other("Missing shell output pipes"));
        };
        let out = ChildStdout::from_std(out)?;
        let err = ChildStderr::from_std(err)?;
        tokio::try_join!(capture(out, stdout), capture(err, stderr))?;
        // A command can close both pipes before exiting. Do not block an
        // executor or orphan a blocking waiter when the request is cancelled.
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::pin!(complete);
    Ok(match timeout_at(deadline, &mut complete).await {
        Ok(Ok(status)) => {
            if job.disarm().is_ok() {
                End::Exit(status.code())
            } else {
                End::Unknown
            }
        }
        Ok(Err(_)) => End::Unknown,
        Err(_) => {
            // A successful termination request or a shell exit alone doesn't
            // prove its descendants stopped. Bound the proof independently.
            let settle = async {
                job.terminate()?;
                complete.await?;
                while !job.is_empty()? {
                    sleep(Duration::from_millis(10)).await;
                }
                std::io::Result::Ok(())
            };
            match timeout(Duration::from_secs(5), settle).await {
                Ok(Ok(())) => End::TimedOut,
                _ => End::Unknown,
            }
        }
    })
}

pub(super) async fn run(
    command: tokio::process::Command,
    title: &str,
    timeout_ms: u64,
    deadline: Instant,
) -> Result<ToolOutput> {
    let title = truncate_str(title, MAX_OUTPUT_LEN);
    if Instant::now() >= deadline {
        return Ok(
            ToolOutput::new("Bash timed out before launch. The command was not started.")
                .with_metadata(
                    json!({"timed_out": true, "timeout_ms": timeout_ms, "exit_code": null}),
                )
                .with_title(title),
        );
    }
    let allowed = super::SHARED_DEVICE_CALL.try_with(|_| ()).is_err();
    let (mut stdout, mut stderr) = (Capture::new(allowed), Capture::new(allowed));
    let end = execute(command, deadline, &mut stdout, &mut stderr).await?;
    terminal_receipt(stdout, stderr, end, title, timeout_ms).await
}

async fn terminal_receipt(
    mut stdout: Capture,
    mut stderr: Capture,
    end: End,
    title: &str,
    timeout_ms: u64,
) -> Result<ToolOutput> {
    let mut text = String::from_utf8_lossy(stdout.prefix()).into_owned();
    if !text.is_empty() && !stderr.prefix().is_empty() {
        text.push('\n');
    }
    text.push_str(&String::from_utf8_lossy(stderr.prefix()));
    let truncated = text.len() > MAX_OUTPUT_LEN;
    let mut logs = stdout.finish("stdout", truncated, true).await;
    logs.push_str(&stderr.finish("stderr", truncated, true).await);
    let (mut notice, mut metadata) = match end {
        End::Exit(code) => {
            let mut receipt = command_receipt(text, code, false).await.with_title(title);
            receipt.output.push_str(&logs);
            return Ok(receipt);
        }
        #[cfg(windows)]
        End::TimedOut => (
            format!(
                "Bash timed out after {timeout_ms}ms. Stopped the Windows command and confirmed its job is empty."
            ),
            json!({"timed_out": true, "timeout_ms": timeout_ms, "exit_code": null}),
        ),
        #[cfg(unix)]
        End::TimedOut => (
            format!(
                "Bash timed out after {timeout_ms}ms. Sent SIGKILL to its process group and reaped the shell."
            ),
            json!({"timed_out": true, "timeout_ms": timeout_ms, "exit_code": null}),
        ),
        End::Unknown => (
            "Could not confirm Bash termination or collect its final receipt.".to_owned(),
            json!({"bash_outcome_unknown": true, "exit_code": null}),
        ),
    };
    notice.push_str(" Check for partial effects. Do not replay the command.");
    if !text.is_empty() {
        notice.push_str("\n\nPartial output:\n");
        notice.push_str(truncate_str(&text, MAX_OUTPUT_LEN));
        if text.len() > MAX_OUTPUT_LEN {
            notice.push_str("\n... (output truncated)");
        }
    }
    if truncated {
        metadata["truncated"] = json!(true);
    }
    notice.push_str(&logs);
    Ok(ToolOutput::new(notice)
        .with_metadata(metadata)
        .with_title(title))
}

#[cfg(all(test, windows))]
#[path = "bash_terminal_windows_tests.rs"]
mod windows_tests;

#[cfg(test)]
#[tokio::test]
async fn capture_keeps_only_a_bounded_binary_prefix() {
    let mut prefix = Capture::new(false);
    capture(tokio::io::repeat(0xff).take(2_000_000), &mut prefix)
        .await
        .unwrap();
    assert_eq!(prefix.prefix().len(), MAX_OUTPUT_LEN + 1);
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn stopping_only_the_leader_does_not_confirm_the_group_outcome() {
    // Deliberately inherit the test's group: the child is not a group
    // leader, so only the direct fallback signal can succeed.
    let mut cmd = tokio::process::Command::new("sleep");
    cmd.arg("5").kill_on_drop(true);
    super::configure_background_command_stdio(&mut cmd);
    let result = run(
        cmd,
        "test",
        100,
        Instant::now() + Duration::from_millis(100),
    )
    .await
    .unwrap();
    assert_eq!(
        result.metadata.unwrap(),
        json!({"bash_outcome_unknown":true,"exit_code":null})
    );
    assert!(result.output.contains("Do not replay"));
}

#[cfg(test)]
#[test]
fn emit_pipe_payload() {
    use std::io::Write;
    if std::env::var_os("JCODE_TEST_EMIT_PIPE_PAYLOAD").is_none() {
        return;
    }
    for (mut pipe, byte) in [
        (Box::new(std::io::stdout()) as Box<dyn Write>, 0xfe),
        (Box::new(std::io::stderr()), 0xfd),
    ] {
        pipe.write_all(&vec![byte; MAX_OUTPUT_LEN * 3]).unwrap();
        pipe.write_all(b"\0tail").unwrap();
        pipe.flush().unwrap();
    }
    std::process::exit(37);
}

#[cfg(test)]
#[tokio::test]
async fn terminal_reads_back_both_real_pipes_and_preserves_exit() {
    let module = module_path!().split_once("::").unwrap().1;
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    cmd.arg("--exact")
        .arg(format!("{module}::emit_pipe_payload"))
        .arg("--nocapture")
        .env("JCODE_TEST_EMIT_PIPE_PAYLOAD", "1")
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    super::configure_background_command_stdio(&mut cmd);
    let deadline = Instant::now() + Duration::from_secs(30);
    let receipt = if super::TERMINAL_SUPPORTED {
        run(cmd, "pipes", 30000, deadline).await.unwrap()
    } else {
        // Older Windows toolchains cannot launch a negotiated command job.
        // Exercise both real pipes with the single-process test fixture.
        let mut child = cmd.spawn().unwrap();
        let (mut out, mut err) = (Capture::new(true), Capture::new(true));
        let (_, _, status) = timeout_at(deadline, async {
            tokio::try_join!(
                capture(child.stdout.take().unwrap(), &mut out),
                capture(child.stderr.take().unwrap(), &mut err),
                child.wait()
            )
        })
        .await
        .unwrap()
        .unwrap();
        terminal_receipt(out, err, End::Exit(status.code()), "pipes", 30000)
            .await
            .unwrap()
    };
    let meta = receipt.metadata.unwrap();
    assert_eq!(meta["exit_code"], 37);
    assert_eq!(meta["truncated"], true);
    assert!(meta.get("output_file").is_none());
    for (label, byte) in [("stdout", 0xfe), ("stderr", 0xfd)] {
        let marker = format!("{label} log (readable only on the execution device): ");
        let path = receipt
            .output
            .lines()
            .find_map(|line| line.strip_prefix(marker.as_str()))
            .unwrap();
        let bytes = std::fs::read(path).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut expected = vec![byte; MAX_OUTPUT_LEN * 3];
        expected.extend_from_slice(b"\0tail");
        assert!(bytes.ends_with(&expected));
    }
}

#[cfg(test)]
#[tokio::test]
async fn terminal_defers_small_stream_and_restricts_shared_capture() {
    let mut small = Capture::new(true);
    small.push(b"small stderr").await;
    assert!(small.log.is_none());
    assert!(small.finish("stderr", false, true).await.is_empty());
    let note = small.finish("stderr", true, true).await;
    let path = note.split_once(": ").unwrap().1;
    assert_eq!(std::fs::read(path).unwrap(), b"small stderr");
    std::fs::remove_file(path).unwrap();
    let mut restricted = Capture::new(false);
    restricted.push(&vec![0; MAX_OUTPUT_LEN + 10]).await;
    assert!(restricted.log.is_none());
    assert!(restricted.finish("stdout", true, true).await.is_empty());
}
