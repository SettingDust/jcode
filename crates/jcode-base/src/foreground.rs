//! Keep one shell-facing waiter across Windows UI restarts. Only the current
//! UI can replace itself. A nested launch inherits the environment but has a
//! different PID, so it starts a separate chain.
use jcode_sys::windows as win;
use std::{
    fs, io,
    path::Path,
    process::{self, Command},
    time::{Duration, Instant},
};

const CHAIN: &str = "JCODE_FOREGROUND_CHAIN";

pub(super) fn replace(cmd: &mut Command) -> io::Result<i32> {
    if let Some(dir) = jcode_env::var_os(CHAIN) {
        let dir = Path::new(&dir);
        if dir.join(process::id().to_string()).exists() {
            if let Ok(event) = win::handoff_event(&event_name(dir), false) {
                let mut child = cmd.env(CHAIN, dir).spawn()?;
                if offer(dir, &event, child.id()) {
                    return Ok(0);
                }
                return child.wait().map(|s| s.code().unwrap_or(1));
            }
        }
    }
    let Some((dir, event)) = tempfile::Builder::new()
        .prefix("jcode-ui-")
        .rand_bytes(24)
        .tempdir()
        .ok()
        .and_then(|d| {
            let event = win::handoff_event(&event_name(d.path()), true).ok()?;
            Some((d, event))
        })
    else {
        return cmd
            .env_remove(CHAIN)
            .status()
            .map(|s| s.code().unwrap_or(1));
    };
    let child = cmd.env(CHAIN, dir.path()).spawn()?;
    let mut pid = child.id();
    let mut current = std::os::windows::io::OwnedHandle::from(child);
    let _ = fs::write(dir.path().join(pid.to_string()), b"");
    while win::wait_for_handoff(&current, &event)? {
        let request = dir.path().join(format!("{pid}.next"));
        let Ok(text) = fs::read_to_string(&request) else {
            continue;
        };
        let Ok(next) = text.parse::<u32>() else {
            continue;
        };
        let Ok(handle) = win::foreground_process(next) else {
            continue;
        };
        // Renaming claims the offer atomically against timeout cancellation.
        if fs::rename(&request, dir.path().join(next.to_string())).is_ok() {
            let _ = fs::remove_file(dir.path().join(pid.to_string()));
            pid = next;
            current = handle;
        }
    }
    win::foreground_exit_code(&current)
}

fn event_name(dir: &Path) -> String {
    format!(
        "Local\\{}",
        dir.file_name().unwrap_or_default().to_string_lossy()
    )
}

// Keep the child handle alive until the waiter acknowledges, even if the
// new UI exits before the waiter wakes up. On failure retain the old wait.
fn offer(dir: &Path, event: &std::os::windows::io::OwnedHandle, next: u32) -> bool {
    let request = dir.join(format!("{}.next", process::id()));

    if fs::write(&request, next.to_string()).is_err() {
        return false;
    }
    if win::signal_handoff(event).is_ok() {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(request.try_exists(), Ok(false)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    matches!(fs::remove_file(request), Err(e) if e.kind()==io::ErrorKind::NotFound)
}
