//! Herdr lifecycle and display metadata belong to the interactive client.
//! One background sender coalesces snapshots. No filesystem or CLI work on redraw.

use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Stable integration id. Must not start with `herdr:`.
const SOURCE: &str = "jcode";
/// Agent name shown in herdr's sidebar and `herdr agent list`.
const AGENT: &str = "jcode";
/// Upper bound on a single herdr CLI call.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// herdr's resume argv limits.
const MAX_RESUME_ARGS: usize = 64;
const MAX_RESUME_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Idle,
    Working,
    Blocked,
}

impl AgentState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
        }
    }
}

/// A state report plus, when known, the session that `resume_argv` reopens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateReport {
    pub state: AgentState,
    pub session_id: Option<String>,
    pub resume_argv: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HerdrEnv {
    bin: String,
    pane_id: String,
}

impl HerdrEnv {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let non_empty = |key: &str| get(key).filter(|value| !value.trim().is_empty());
        if non_empty("HERDR_ENV").as_deref() != Some("1") {
            return None;
        }
        // The socket must exist for the CLI to reach herdr; require it as the
        // docs do, even though we talk to herdr through its binary.
        non_empty("HERDR_SOCKET_PATH")?;
        Some(Self {
            bin: non_empty("HERDR_BIN_PATH")?,
            pane_id: non_empty("HERDR_PANE_ID")?,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Display {
    pub title: String,
    pub activity: &'static str,
    pub progress: String,
    pub swarm: String,
    pub background: usize,
    pub compacting: bool,
    pub context: Option<u32>,
    pub diff: (usize, usize),
    pub model: String,
    pub provider: String,
    pub effort: String,
}

fn clean(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect()
}

fn metadata_args(pane: &str, display: Option<&Display>, seq: u64) -> Vec<String> {
    let mut args = [
        "pane",
        "report-metadata",
        pane,
        "--source",
        "jcode:ui",
        "--agent",
        AGENT,
        "--applies-to-source",
        SOURCE,
        "--seq",
    ]
    .map(str::to_owned)
    .to_vec();
    args.push(seq.to_string());
    if let Some(d) = display {
        args.extend([
            "--ttl-ms".into(),
            "600000".into(),
            "--state-label".into(),
            format!("working={}", d.activity),
            "--state-label".into(),
            "blocked=Authorization required".into(),
            "--state-label".into(),
            if d.compacting {
                "idle=Compacting"
            } else {
                "idle=Idle"
            }
            .into(),
        ]);
    } else {
        args.push("--clear-state-labels".into());
    }
    let empty = Display::default();
    let d = display.unwrap_or(&empty);
    let title = clean(&d.title);
    if title.is_empty() {
        args.extend(["--clear-title".into(), "--clear-display-agent".into()]);
    } else {
        args.extend([
            "--title".into(),
            title.clone(),
            "--display-agent".into(),
            clean(&format!("Jcode · {title}")),
        ]);
    }
    for (key, value) in [
        ("title", title),
        ("progress", d.progress.clone()),
        ("swarm", d.swarm.clone()),
        (
            "bg",
            if d.background > 0 {
                d.background.to_string()
            } else {
                String::new()
            },
        ),
        (
            "compaction",
            if d.compacting { "Compacting" } else { "" }.into(),
        ),
        (
            "ctx",
            d.context.map(|n| format!("{n}%")).unwrap_or_default(),
        ),
        (
            "diff",
            if d.diff != (0, 0) {
                format!("+{} -{}", d.diff.0, d.diff.1)
            } else {
                String::new()
            },
        ),
        ("model", clean(&d.model)),
        ("provider", clean(&d.provider)),
        ("effort", clean(&d.effort)),
    ] {
        if value.is_empty() {
            args.extend(["--clear-token".into(), format!("jcode_{key}")]);
        } else {
            args.extend(["--token".into(), format!("jcode_{key}={value}")]);
        }
    }
    args
}

#[derive(Clone)]
struct Snapshot {
    report: StateReport,
    display: Display,
}

#[derive(Default)]
struct Slot {
    latest: Option<Snapshot>,
    dirty: bool,
    released: bool,
    finished: bool,
}

type Mailbox = Arc<(Mutex<Slot>, Condvar)>;
struct Reporter {
    slot: Mailbox,
    connected: Arc<AtomicBool>,
}

static REPORTER: OnceLock<Option<Reporter>> = OnceLock::new();
static LAST_SEQ: Mutex<u64> = Mutex::new(0);
/// Set once herdr rejects a report carrying a resume command. herdr older
/// than 0.9.2 fails the whole report with a usage error on the `--` resume
/// separator, so after that we keep reporting state without it.
static RESUME_UNSUPPORTED: AtomicBool = AtomicBool::new(false);

fn reporter() -> Option<&'static Reporter> {
    REPORTER
        .get_or_init(|| {
            let env = HerdrEnv::from_lookup(|key| jcode_env::var(key).ok())?;
            crate::logging::info(&format!(
                "herdr: reporting agent state for pane {}",
                env.pane_id
            ));
            let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
            let worker_slot = Arc::clone(&slot);
            let connected = Arc::new(AtomicBool::new(false));
            let ready = connected.clone();
            let spawned = std::thread::Builder::new()
                .name("herdr-reporter".into())
                .spawn(move || worker_loop(env, worker_slot, ready));
            if let Err(error) = spawned {
                crate::logging::warn(&format!("herdr: failed to start reporter: {error}"));
                return None;
            }
            Some(Reporter { slot, connected })
        })
        .as_ref()
}

pub(super) fn show_title() -> bool {
    static SHOW: OnceLock<bool> = OnceLock::new();
    *SHOW.get_or_init(|| jcode_env::var("JCODE_HERDR_TITLE").as_deref() != Ok("0"))
}

pub(super) fn active() -> bool {
    core_terminal() || reporter().is_some()
}

// Herdr App runs on hc, a separate runtime from Herdr TUI. Only the
// interactive client can address its own terminal via OSC 7501.
pub(super) fn core_terminal() -> bool {
    static CORE: OnceLock<bool> = OnceLock::new();
    *CORE.get_or_init(|| {
        use std::io::IsTerminal;
        jcode_env::var("HC_TERMINAL_ID").is_ok_and(|id| !id.trim().is_empty())
            && std::io::stdout().is_terminal()
            && reporter().is_none()
    })
}

static CORE_REPORTED: AtomicBool = AtomicBool::new(false);

pub(super) fn report_core(state: AgentState) -> bool {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let sent = write!(out, "\x1b]7501;state={}:app=jcode\x1b\\", state.as_str())
        .and_then(|_| out.flush())
        .is_ok();
    if sent {
        CORE_REPORTED.store(true, Ordering::Relaxed);
    }
    sent
}

pub(super) fn connected() -> bool {
    CORE_REPORTED.load(Ordering::Relaxed)
        || reporter().is_some_and(|r| r.connected.load(Ordering::Relaxed))
}

pub(super) fn sync(state: AgentState, id: &str, display: Display) {
    let Some(r) = reporter() else { return };
    let mut slot = lock(&r.slot.0);
    if slot.released {
        return;
    }
    if let Some(current) = &mut slot.latest
        && current.report.session_id.as_deref() == Some(id)
    {
        if current.report.state == state && current.display == display {
            return;
        }
        current.report.state = state;
        current.display = display;
    } else {
        slot.latest = Some(Snapshot {
            report: StateReport {
                state,
                session_id: Some(id.into()),
                resume_argv: resume_argv_for_session(id, |key| jcode_env::var(key).ok()),
            },
            display,
        });
    }
    slot.dirty = true;
    r.slot.1.notify_one();
}

/// Only quit releases ownership. Serialize cleanup after any in-flight report.
pub fn release() {
    if CORE_REPORTED.swap(false, Ordering::Relaxed) {
        // PowerShell does not automatically clear status when the shell resumes.
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"\x1b]7501;state=clear\x1b\\").and_then(|_| out.flush());
        return;
    }
    let Some(Some(r)) = REPORTER.get() else {
        return;
    };
    let mut slot = lock(&r.slot.0);
    if slot.released || slot.latest.is_none() {
        return;
    }
    slot.released = true;
    r.slot.1.notify_one();
    let _done = r
        .slot
        .1
        .wait_timeout_while(slot, COMMAND_TIMEOUT, |s| !s.finished);
}

fn worker_loop(env: HerdrEnv, slot: Mailbox, connected: Arc<AtomicBool>) {
    let mut sent: Option<StateReport> = None;
    let mut shown = None;
    let mut failures = 0u32;
    let mut refresh = Instant::now();
    loop {
        let snapshot = {
            let mut guard = lock(&slot.0);
            while !guard.released && !guard.dirty {
                if guard.latest.is_none() {
                    guard = slot.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                } else {
                    let delay = refresh.saturating_duration_since(Instant::now());
                    if delay.is_zero() {
                        break;
                    }
                    guard = slot
                        .1
                        .wait_timeout(guard, delay)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
            if guard.released {
                break;
            }
            guard.dirty = false;
            guard.latest.clone().expect("pending Herdr snapshot")
        };
        let renew = Instant::now() >= refresh && failures == 0;
        if renew || sent.as_ref() != Some(&snapshot.report) {
            let ok = send_report(&env, snapshot.report.clone());
            connected.store(ok, Ordering::Relaxed);
            if sent.as_ref().map(|r| &r.session_id) != Some(&snapshot.report.session_id) || renew {
                shown = None;
            }
            sent = ok.then_some(snapshot.report);
        }
        if sent.is_some() && shown.as_ref() != Some(&snapshot.display) {
            // A switch while the lifecycle call was in flight supersedes its title.
            let guard = lock(&slot.0);
            if guard.dirty || guard.released {
                continue;
            }
            drop(guard);
            let args = metadata_args(&env.pane_id, Some(&snapshot.display), next_seq());
            let result = run_herdr(&env.bin, &args);
            shown = result
                .is_some_and(|s| s.success())
                .then_some(snapshot.display);
        }
        failures = if sent.is_some() && shown.is_some() {
            0
        } else {
            (failures + 1).min(6)
        };
        refresh =
            Instant::now() + Duration::from_secs(if failures == 0 { 300 } else { 1 << failures });
    }
    run_herdr(&env.bin, &metadata_args(&env.pane_id, None, next_seq()));
    run_herdr(&env.bin, &release_args(&env.pane_id, next_seq()));
    lock(&slot.0).finished = true;
    slot.1.notify_all();
}

fn send_report(env: &HerdrEnv, mut report: StateReport) -> bool {
    if RESUME_UNSUPPORTED.load(Ordering::Relaxed) {
        report.resume_argv = None;
    }
    let status = run_herdr(&env.bin, &report_args(&env.pane_id, &report, next_seq()));
    // A timeout or server error must not permanently disable resume.
    if !(is_usage_error(status) && resume_command(&report).is_some()) {
        return status.is_some_and(|s| s.success());
    }
    report.resume_argv = None;
    let retry = run_herdr(&env.bin, &report_args(&env.pane_id, &report, next_seq()));
    if retry.is_some_and(|status| status.success()) {
        RESUME_UNSUPPORTED.store(true, Ordering::Relaxed);
        crate::logging::info(
            "herdr: this herdr rejects resume commands (needs 0.9.2+), reporting state only",
        );
    }
    retry.is_some_and(|s| s.success())
}

/// Exit code clap-based CLIs such as herdr use for argument/usage errors.
const USAGE_ERROR_EXIT_CODE: i32 = 2;

fn is_usage_error(status: Option<ExitStatus>) -> bool {
    status.and_then(|status| status.code()) == Some(USAGE_ERROR_EXIT_CODE)
}

/// The resume command [`report_args`] sends after `--`, if any. herdr only
/// accepts one alongside a session id, and only when it passes its validation.
fn resume_command(report: &StateReport) -> Option<&Vec<String>> {
    report.session_id.as_ref()?;
    report
        .resume_argv
        .as_ref()
        .filter(|argv| valid_resume_argv(argv))
}

/// Strictly increasing across reports, sessions, and exec reloads: wall-clock
/// microseconds, bumped past the previous value if the clock stalls.
fn next_seq() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0);
    let mut last = lock(&LAST_SEQ);
    *last = now.max(last.saturating_add(1));
    *last
}

fn report_args(pane_id: &str, report: &StateReport, seq: u64) -> Vec<String> {
    let mut args: Vec<String> = [
        "pane",
        "report-agent",
        pane_id,
        "--source",
        SOURCE,
        "--agent",
        AGENT,
        "--state",
        report.state.as_str(),
        "--seq",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(seq.to_string());
    if report.state == AgentState::Blocked {
        args.extend(["--message".into(), "Authorization required".into()]);
    }
    if let Some(session_id) = report.session_id.as_deref() {
        args.push("--agent-session-id".into());
        args.push(session_id.to_string());
        if let Some(argv) = resume_command(report) {
            args.push("--".into());
            args.extend(argv.iter().cloned());
        }
    }
    args
}

fn release_args(pane_id: &str, seq: u64) -> Vec<String> {
    vec![
        "pane".into(),
        "release-agent".into(),
        pane_id.into(),
        "--source".into(),
        SOURCE.into(),
        "--agent".into(),
        AGENT.into(),
        "--seq".into(),
        seq.to_string(),
    ]
}

/// herdr rejects resume commands whose first word is a path, that contain an
/// apostrophe or control character, or that exceed 64 args / 8 KiB.
pub fn valid_resume_argv(argv: &[String]) -> bool {
    let Some(program) = argv.first() else {
        return false;
    };
    if program.is_empty() || program.contains('/') || program.contains('\\') {
        return false;
    }
    if argv.len() > MAX_RESUME_ARGS {
        return false;
    }
    let total: usize = argv.iter().map(|arg| arg.len()).sum::<usize>() + argv.len();
    if total > MAX_RESUME_BYTES {
        return false;
    }
    argv.iter()
        .all(|arg| !arg.contains('\'') && !arg.chars().any(char::is_control))
}

/// Command that reopens `session_id` from the pane's working directory,
/// keeping SSH attach targets and self-dev mode so the resumed client
/// behaves like this one. The model and provider live with the session.
fn resume_argv_for_session(
    session_id: &str,
    get: impl Fn(&str) -> Option<String>,
) -> Option<Vec<String>> {
    let mut argv = vec!["jcode".to_string()];
    if let Some(host) = get("JCODE_SSH_REMOTE").filter(|h| !h.trim().is_empty()) {
        argv.extend(["--ssh".to_string(), host]);
        for (flag, variable) in [
            ("--ssh-binary", "JCODE_SSH_BINARY"),
            ("--ssh-server-socket", "JCODE_SSH_SERVER_SOCKET"),
            ("--remote-working-dir", "JCODE_SSH_WORKING_DIR"),
        ] {
            if let Some(value) = get(variable) {
                argv.extend([flag.to_string(), value]);
            }
        }
    }
    argv.extend(["--resume".to_string(), session_id.to_string()]);
    if get(jcode_selfdev_types::CLIENT_SELFDEV_ENV).is_some() {
        argv.push("self-dev".to_string());
    }
    valid_resume_argv(&argv).then_some(argv)
}

/// Run one herdr CLI call with a timeout. Returns its exit status, or `None`
/// when it could not be started or timed out.
fn run_herdr(bin: &str, args: &[String]) -> Option<ExitStatus> {
    let child = jcode_env::command(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("JCODE_HOOKS_DISABLED", "1")
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            crate::logging::warn(&format!("herdr: failed to run {bin}: {error}"));
            return None;
        }
    };
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    crate::logging::info(&format!(
                        "herdr: `{} {}` exited with {status}",
                        bin,
                        args.get(1).map(String::as_str).unwrap_or("")
                    ));
                }
                return Some(status);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                crate::logging::warn("herdr: report timed out");
                return None;
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Option<HerdrEnv> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        HerdrEnv::from_lookup(|key| map.get(key).cloned())
    }

    #[test]
    fn activates_only_inside_herdr_with_all_vars() {
        let full = [
            ("HERDR_ENV", "1"),
            ("HERDR_PANE_ID", "p1"),
            ("HERDR_BIN_PATH", "/usr/bin/herdr"),
            ("HERDR_SOCKET_PATH", "/tmp/herdr.sock"),
        ];
        assert_eq!(
            env(&full),
            Some(HerdrEnv {
                bin: "/usr/bin/herdr".into(),
                pane_id: "p1".into()
            })
        );
        assert_eq!(env(&[]), None);
        let mut not_one = full;
        not_one[0] = ("HERDR_ENV", "0");
        assert_eq!(env(&not_one), None);
        for skip in 1..full.len() {
            let partial: Vec<_> = full
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != skip)
                .map(|(_, kv)| *kv)
                .collect();
            assert_eq!(env(&partial), None, "missing {}", full[skip].0);
        }
    }

    #[test]
    fn report_args_include_resume_command_after_separator() {
        let report = StateReport {
            state: AgentState::Idle,
            session_id: Some("session_fox_123".into()),
            resume_argv: resume_argv_for_session("session_fox_123", |_| None),
        };
        assert_eq!(
            report_args("p1", &report, 42),
            [
                "pane",
                "report-agent",
                "p1",
                "--source",
                "jcode",
                "--agent",
                "jcode",
                "--state",
                "idle",
                "--seq",
                "42",
                "--agent-session-id",
                "session_fox_123",
                "--",
                "jcode",
                "--resume",
                "session_fox_123"
            ]
        );
    }

    #[test]
    fn herdr_display_is_guarded_and_cleanup_clears_all_owned_tokens() {
        let d = Display {
            title: "--中文\n标题".into(),
            progress: "1/2".into(),
            activity: "Editing",
            ..Default::default()
        };
        let args = metadata_args("w1:p1", Some(&d), 1);
        assert!(
            args.windows(2)
                .any(|a| a == ["--applies-to-source", SOURCE])
        );
        assert!(args.windows(2).any(|a| a == ["--title", "--中文标题"]));
        assert!(args.iter().any(|a| a == "working=Editing"));
        let cleanup = metadata_args("w1:p1", None, 2);
        assert!(cleanup.iter().any(|a| a == "--clear-display-agent"));
        for token in args.windows(2).filter(|pair| pair[0] == "--token") {
            let key = token[1].split_once('=').unwrap().0;
            assert!(cleanup.windows(2).any(|p| p == ["--clear-token", key]));
        }
    }

    #[test]
    fn report_args_without_session_omit_resume() {
        let report = StateReport {
            state: AgentState::Working,
            session_id: None,
            resume_argv: None,
        };
        let args = report_args("p1", &report, 7);
        assert_eq!(&args[7..], ["--state", "working", "--seq", "7"]);
    }

    #[test]
    fn release_args_match_herdr_cli() {
        assert_eq!(
            release_args("p1", 9),
            [
                "pane",
                "release-agent",
                "p1",
                "--source",
                "jcode",
                "--agent",
                "jcode",
                "--seq",
                "9"
            ]
        );
    }

    #[test]
    fn resume_argv_validation_follows_herdr_rules() {
        let ok =
            |v: &[&str]| valid_resume_argv(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(ok(&["jcode", "--resume", "session_a"]));
        assert!(!ok(&[]));
        assert!(!ok(&["/usr/bin/jcode"]));
        assert!(!ok(&["jcode", "it's"]));
        assert!(!ok(&["jcode", "a\nb"]));
        assert!(!ok(&vec!["x"; 65]));
        assert!(!ok(&["jcode", &"x".repeat(9000)]));
        assert_eq!(resume_argv_for_session("bad'id", |_| None), None);
    }

    #[test]
    fn resume_argv_keeps_ssh_target_and_selfdev() {
        let vars: std::collections::HashMap<&str, &str> = [
            ("JCODE_SSH_REMOTE", "devbox"),
            ("JCODE_SSH_WORKING_DIR", "/srv/repo"),
            (jcode_selfdev_types::CLIENT_SELFDEV_ENV, "1"),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            resume_argv_for_session("session_a", |k| vars.get(k).map(|v| v.to_string())).unwrap(),
            [
                "jcode",
                "--ssh",
                "devbox",
                "--remote-working-dir",
                "/srv/repo",
                "--resume",
                "session_a",
                "self-dev"
            ]
        );
    }

    #[test]
    fn seq_is_strictly_increasing() {
        let a = next_seq();
        let b = next_seq();
        let c = next_seq();
        assert!(a < b && b < c);
    }

    /// Fake herdr for `send_report` tests. Each call is logged; any call
    /// carrying the `--` resume separator exits with `resume_exit_code`.
    /// Holds the test lock and resets [`RESUME_UNSUPPORTED`] on drop, so a
    /// failing assertion cannot leak the global flag into other tests.
    #[cfg(unix)]
    struct FakeHerdr {
        dir: std::path::PathBuf,
        env: HerdrEnv,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    #[cfg(unix)]
    impl FakeHerdr {
        fn new(resume_exit_code: i32) -> Self {
            use std::os::unix::fs::PermissionsExt;
            static SERIAL: Mutex<()> = Mutex::new(());
            let serial = lock(&SERIAL);
            RESUME_UNSUPPORTED.store(false, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "jcode-herdr-fake-{}-{}",
                std::process::id(),
                next_seq()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("herdr");
            // The script logs next to itself via `$0` rather than embedding
            // the temp path, so any `TMPDIR` (spaces, quotes) works.
            std::fs::write(
                &bin,
                format!(
                    "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/calls.log\"\nfor a in \"$@\"; do [ \"$a\" = -- ] && exit {resume_exit_code}; done\nexit 0\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let env = HerdrEnv {
                bin: bin.display().to_string(),
                pane_id: "p1".into(),
            };
            Self {
                dir,
                env,
                _serial: serial,
            }
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    #[cfg(unix)]
    impl Drop for FakeHerdr {
        fn drop(&mut self) {
            RESUME_UNSUPPORTED.store(false, Ordering::Relaxed);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    fn idle_report_with_resume() -> StateReport {
        StateReport {
            state: AgentState::Idle,
            session_id: Some("session_fox_1".into()),
            resume_argv: resume_argv_for_session("session_fox_1", |_| None),
        }
    }

    #[cfg(unix)]
    #[test]
    fn report_falls_back_to_state_only_when_herdr_rejects_resume() {
        // herdr < 0.9.2 treats the `--` resume separator as a usage error.
        let herdr = FakeHerdr::new(USAGE_ERROR_EXIT_CODE);
        send_report(&herdr.env, idle_report_with_resume());
        assert!(RESUME_UNSUPPORTED.load(Ordering::Relaxed));
        send_report(&herdr.env, idle_report_with_resume());

        let calls = herdr.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0].contains(" -- jcode --resume session_fox_1"));
        assert!(!calls[1].contains(" -- "));
        assert!(calls[1].contains("--agent-session-id session_fox_1"));
        // Remembered: later reports skip the doomed first attempt.
        assert!(!calls[2].contains(" -- "));
    }

    #[cfg(unix)]
    #[test]
    fn report_keeps_resume_after_non_usage_failure() {
        // A transient failure (not a usage error) must not disable resume.
        let herdr = FakeHerdr::new(1);
        send_report(&herdr.env, idle_report_with_resume());
        assert!(!RESUME_UNSUPPORTED.load(Ordering::Relaxed));

        let calls = herdr.calls();
        assert_eq!(calls.len(), 1, "no state-only retry expected: {calls:?}");
        assert!(calls[0].contains(" -- jcode --resume session_fox_1"));
    }
}
