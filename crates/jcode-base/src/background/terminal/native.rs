//! A local ConPTY lives in its own Jcode process, independent of server reloads.
use super::*;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::process::Stdio;

pub fn serve(token: &str, cwd: &Path) -> Result<()> {
    ensure!(
        Uuid::parse_str(token)?.simple().to_string() == token,
        "Invalid host ID"
    );
    serve_in(token, cwd, &root()?)
}

fn serve_in(token: &str, cwd: &Path, dir: &Path) -> Result<()> {
    let _host = lock(&dir.join(format!("{token}.host")))?;
    let pair = native_pty_system().openpty(PtySize {
        rows: 64,
        cols: 180,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut cmd = CommandBuilder::new("pwsh");
    cmd.args(["-NoLogo", "-NoProfile", "-File"]);
    cmd.arg(dir.join("driver-v1.ps1"));
    cmd.arg(dir);
    cmd.cwd(cwd);
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let result = (|| -> Result<()> {
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let screen = dir.join(format!("{token}.screen"));
        let (tx, rx) = std::sync::mpsc::sync_channel(32);
        std::thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let send = dir.join(format!("{token}.send"));
        let kill = dir.join(format!("{token}.kill"));
        let mut parser = vt100::Parser::new(64, 180, 1936);
        // portable-pty enables PSEUDOCONSOLE_INHERIT_CURSOR. ConPTY blocks
        // startup until it receives a cursor report, consuming any early input.
        let mut startup = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !startup.windows(4).any(|bytes| bytes == b"\x1b[6n") {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            startup.extend(
                rx.recv_timeout(remaining)
                    .context("ConPTY did not request cursor position")?,
            );
            ensure!(startup.len() < 65536, "Unexpected ConPTY startup output");
        }
        writer.write_all(b"\x1b[1;1R")?;
        writer.flush()?;
        parser.process(&startup);
        std::fs::write(dir.join(format!("{token}.ready")), [])?;
        let mut dirty = false;
        let mut last = std::time::Instant::now();
        while !kill.exists() && child.try_wait()?.is_none() {
            if send.exists() {
                let line = std::fs::read(&send)?;
                writer.write_all(&line)?;
                writer.write_all(b"\r")?;
                writer.flush()?;
                std::fs::remove_file(&send)?;
            }
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(bytes) => {
                    parser.process(&bytes);
                    dirty = true;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(_) => {}
            }
            if dirty && last.elapsed() >= Duration::from_millis(40) {
                let mut text = String::new();
                parser.set_scrollback(1936);
                while parser.screen().scrollback() > 0 {
                    let n = parser.screen().scrollback().min(64);
                    let prefix = parser
                        .screen()
                        .rows(0, 180)
                        .take(n)
                        .collect::<Vec<_>>()
                        .join("\n");
                    // Read pages in order from oldest to newest.
                    let offset = parser.screen().scrollback() - n;
                    parser.set_scrollback(offset);
                    text.push_str(&prefix);
                    text.push('\n');
                }
                text.push_str(&parser.screen().contents());
                crate::storage::write_text_secret(&screen, &text)?;
                dirty = false;
                last = std::time::Instant::now();
            }
        }
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn running(path: &Path) -> Result<bool> {
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    match f.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

pub(super) async fn launch(token: &str, cwd: &Path, dir: &Path) -> Result<String> {
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .args(["__pty-host", token])
        .current_dir(cwd)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    for _ in 0..200 {
        ensure!(
            child.try_wait()?.is_none(),
            "Local ConPTY host exited at startup. Check PowerShell 7 installation"
        );
        if dir.join(format!("{token}.ready")).exists() {
            return Ok(format!("local-{token}"));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = child.kill().await;
    anyhow::bail!("ConPTY launch timeout")
}

pub(super) async fn request(token: &str, args: &[&str]) -> Result<Value> {
    ensure!(
        Uuid::parse_str(token)?.simple().to_string() == token,
        "Invalid host ID"
    );
    let dir = root()?;
    let host = dir.join(format!("{token}.host"));
    let live = host.exists() && running(&host)?;
    let mut response = Value::Null;
    match args[0] {
        "get" if live => {
            response = serde_json::json!({"state":"live","labels":{"jcode_pty":token}})
        }
        "get" => (),
        "read" => {
            response = serde_json::json!({"text":std::fs::read_to_string(dir.join(format!("{token}.screen")))?})
        }
        "send" | "kill" => {
            ensure!(live, "Terminal ended");
            let send = dir.join(format!("{token}.{}", args[0]));
            ensure!(!send.exists(), "Previous request still pending");
            crate::storage::write_text_secret(
                &send,
                if args[0] == "send" {
                    args.last().unwrap()
                } else {
                    ""
                },
            )?;
            for _ in 0..200 {
                if if args[0] == "send" {
                    !send.exists()
                } else {
                    !running(&host)?
                } {
                    return Ok(response);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            anyhow::bail!("Request outcome unknown. Do not retry")
        }
        _ => anyhow::bail!("Unsupported local terminal operation"),
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows ConPTY and pwsh"]
    fn first_line_is_not_consumed_as_a_cursor_reply() -> Result<()> {
        let token = Uuid::new_v4().simple().to_string();
        let dir = tempfile::tempdir()?;
        let path = dir.path().to_owned();
        crate::storage::write_text_secret(
            &path.join("driver-v1.ps1"),
            include_str!("../terminal.ps1"),
        )?;
        let task = Uuid::new_v4().simple().to_string();
        crate::storage::write_text_secret(
            &path.join(format!("{task}.pending")),
            "Write-Output 'first-line-ok'; exit 0",
        )?;
        crate::storage::write_text_secret(&path.join(format!("{token}.send")), &task)?;
        let host = std::thread::spawn({
            let token = token.clone();
            let path = path.clone();
            move || serve_in(&token, &path, &path)
        });
        let start = std::time::Instant::now();
        let screen = path.join(format!("{token}.screen"));
        while !host.is_finished() && start.elapsed() < Duration::from_secs(12) {
            if path.join(format!("{task}.done")).exists()
                && std::fs::read_to_string(&screen)
                    .is_ok_and(|s| s.contains(&format!("JC_END_{task}")))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::write(path.join(format!("{token}.kill")), [])?;
        host.join().expect("host panicked")?;
        let receipt = std::fs::read_to_string(path.join(format!("{task}.done")))?;
        assert_eq!(receipt.lines().next(), Some("0"));
        assert_eq!(
            super::super::excerpt(&std::fs::read_to_string(screen)?, &task, true)
                .unwrap()
                .trim(),
            "first-line-ok"
        );
        Ok(())
    }
}
