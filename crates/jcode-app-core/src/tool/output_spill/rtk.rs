//! RTK only sees completed local output. Never feed an existing preview into a filter.
use super::{LIMIT, MAX_LINES, save};
use crate::tool::{bash, codemode};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_INPUT: usize = 2 * 1024 * 1024;
// Windows process startup alone can exceed two seconds under build load.
const PIPE_TIMEOUT: Duration = Duration::from_secs(if cfg!(windows) { 5 } else { 2 });

pub(in crate::tool) fn filter(command: &str) -> Option<&'static str> {
    if codemode::in_script()
        || bash::SHARED_DEVICE_CALL.try_with(|_| ()).is_ok()
        || bash::TERMINAL_CALL.try_with(|_| ()).is_ok()
        || command.contains(['\n', '\r', '|', '&', ';', '>', '<', '`', '$', '(', ')'])
        || command.contains("--json")
        || command.contains("--format")
        || command.contains("--porcelain")
        || command.contains("--message-format")
        || command.contains("--pretty")
    {
        return None;
    }
    let mut args = command.split_ascii_whitespace();
    match (args.next()?, args.next()) {
        ("cargo", Some("test")) => Some("cargo-test"),
        ("pytest", _) => Some("pytest"),
        ("python" | "python3", Some("-m")) if args.next() == Some("pytest") => Some("pytest"),
        ("rg", _) => Some("rg"),
        ("grep", _) => Some("grep"),
        ("git", Some("diff")) => Some("git-diff"),
        ("git", Some("status")) => Some("git-status"),
        ("git", Some("log")) => Some("git-log"),
        _ => None,
    }
}

fn binary() -> Option<PathBuf> {
    match std::env::var_os("JCODE_RTK") {
        Some(value) => {
            let path = PathBuf::from(value);
            path.is_absolute().then_some(path)
        }
        None => std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(if cfg!(windows) { "rtk.exe" } else { "rtk" }))
            .find(|path| path.is_file()),
    }
}

async fn pipe(filter: &str, input: &str) -> Option<String> {
    let exe = tokio::task::spawn_blocking(binary).await.ok()??;
    let mut command = tokio::process::Command::new(exe);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let mut child = command
        .args(["pipe", "--filter", filter])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?.take((LIMIT + 1) as u64);
    let mut result = String::new();
    let write = async move { stdin.write_all(input.as_bytes()).await };
    let (_, n) = tokio::try_join!(write, stdout.read_to_string(&mut result)).ok()?;
    if n > LIMIT || !child.wait().await.ok()?.success() {
        return None;
    }
    Some(result)
}

fn valid(filter: &str, raw: &str, result: &str) -> bool {
    if result.trim().is_empty() || result.contains(['\0', '\u{fffd}']) {
        return false;
    }
    match filter {
        "rg" | "grep" => result.starts_with(&format!("{} matches in ", raw.lines().count())),
        "cargo-test" => {
            raw.contains("test result: ok.")
                && result.starts_with("cargo test:")
                && result.contains(" passed")
        }
        "pytest" => {
            raw.contains(" passed") && result.starts_with("Pytest:") && result.contains(" passed")
        }
        "git-diff" => raw.starts_with("diff --git ") && result.contains("@@"),
        "git-log" => {
            raw.starts_with("commit ")
                || raw
                    .split_whitespace()
                    .next()
                    .is_some_and(|s| s.len() >= 7 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        }
        "git-status" => raw.starts_with("## ") || raw.starts_with("On branch "),
        _ => false,
    }
}

pub(in crate::tool) async fn apply(
    filter: &str,
    preview: &mut String,
    meta: &mut Value,
    existing: Option<PathBuf>,
) {
    if meta["exit_code"] != 0
        || meta["capture_truncated"] == true
        || !meta["output_file_error"].is_null()
    {
        return;
    }
    let path = meta["output_file"].as_str().map(PathBuf::from).or(existing);
    let stored;
    let raw = if meta["truncated"] == true {
        let Some(path) = path.as_ref() else { return };
        let Some(size) = meta["total_bytes"]
            .as_u64()
            .filter(|&size| size <= MAX_INPUT as u64)
        else {
            return;
        };
        let Ok(file) = tokio::fs::File::open(path).await else {
            return;
        };
        let mut text = String::new();
        if file.take(size + 1).read_to_string(&mut text).await.ok() != Some(size as usize) {
            return;
        }
        stored = text;
        stored.as_str()
    } else {
        preview.as_str()
    };
    if !(4096..=MAX_INPUT).contains(&raw.len())
        || raw.contains(['\0', '\u{fffd}'])
        || raw.lines().any(|line| {
            [
                "fatal:",
                "error:",
                "warning:",
                "error[",
                "Traceback ",
                "test result: FAILED",
            ]
            .iter()
            .any(|prefix| line.trim_start().starts_with(prefix))
        })
    {
        return;
    }
    let Ok(Some(result)) = tokio::time::timeout(PIPE_TIMEOUT, pipe(filter, raw)).await else {
        return;
    };
    let budget = LIMIT.min(preview.len() * 4 / 5);
    if result.len() >= budget || !valid(filter, raw, &result) {
        return;
    }
    let new_file = path.is_none();
    let path = match path {
        Some(path) => path,
        None => {
            let data = raw.to_owned();
            let Ok(Ok(path)) = tokio::task::spawn_blocking(move || {
                save(&crate::storage::jcode_dir()?.join("tool-output"), &data)
            })
            .await
            else {
                return;
            };
            path
        }
    };
    let lines = raw.lines().count();
    let message = format!(
        "[RTK {filter} preview, {lines} lines total. Full output: {} (read with start_line and limit)]\n{result}",
        path.display()
    );
    if message.len() > budget || message.lines().count() > MAX_LINES {
        if new_file {
            let _ = tokio::fs::remove_file(path).await;
        }
        return;
    }
    meta["output_file"] = json!(path);
    meta["rtk_filter"] = json!(filter);
    meta["compressed"] = json!(true);
    meta["truncated"] = json!(true);
    meta["total_bytes"] = json!(raw.len());
    meta["total_lines"] = json!(lines);
    meta["preview_bytes"] = json!(result.len());
    *preview = message;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_commands_only() {
        assert_eq!(filter("cargo test -p demo"), Some("cargo-test"));
        assert_eq!(filter("python -m pytest -v"), Some("pytest"));
        for command in [
            "rtk git diff",
            "rg --json x",
            "git status --porcelain",
            "git diff | cat",
            "cargo check",
            "rg x; echo done",
        ] {
            assert_eq!(filter(command), None);
        }
        assert!(!valid(
            "pytest",
            "fatal: failed",
            "Pytest: No tests collected"
        ));
        assert!(!valid("rg", "a:1:hit", "2 matches in 1F:"));
    }

    #[tokio::test]
    #[ignore = "requires rg, rtk pipe and an isolated JCODE_HOME"]
    async fn bash_rg_round_trip() {
        use crate::tool::{Tool, ToolContext, ToolExecutionMode};
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            session_id: "rtk-test".into(),
            message_id: "test".into(),
            tool_call_id: "search".into(),
            working_dir: Some(dir.path().into()),
            stdin_request_tx: None,
            graceful_shutdown_signal: None,
            execution_mode: ToolExecutionMode::Direct,
        };
        let name = "long_file_name_for_rtk_test.txt";
        for count in [200, 4000] {
            let data: String = (1..=count).map(|i| format!("needle_{i}\n")).collect();
            std::fs::write(dir.path().join(name), data).unwrap();
            let out = bash::BashTool::new()
                .execute(
                    json!({"command":format!("rg -nH needle {name}")}),
                    ctx.clone(),
                )
                .await
                .unwrap();
            let meta = out.metadata.unwrap();
            assert_eq!(meta["exit_code"], 0, "{meta}");
            assert_eq!(
                meta["rtk_filter"],
                "rg",
                "{meta}: {}",
                &out.output[..out.output.floor_char_boundary(250)]
            );
            let path = meta["output_file"].as_str().unwrap();
            let raw = std::fs::read_to_string(path).unwrap();
            assert_eq!(raw.lines().count(), count);
            assert!(raw.contains("100:needle_100"));
            assert!(out.output.contains(path) && out.output.len() < raw.len() / 2);
            eprintln!("{count} hits: {} -> {} bytes", raw.len(), out.output.len());
            std::fs::remove_file(path).unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "requires rtk pipe and an isolated JCODE_HOME"]
    async fn real_pipe_and_recovery() {
        let raw: String = (1..=240)
            .map(|i| format!("src/long_file_name.rs:{i}:fn hit_{i}() {{}}\n"))
            .collect();
        let mut preview = raw.clone();
        let mut meta = json!({"exit_code":0});
        apply("rg", &mut preview, &mut meta, None).await;
        assert_eq!(meta["rtk_filter"], "rg");
        assert!(preview.contains("240 matches") && preview.len() <= raw.len() * 4 / 5);
        let path = meta["output_file"].as_str().unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
        std::fs::remove_file(path).unwrap();
        let mut failed = raw.clone();
        let mut meta = json!({"exit_code":7});
        apply("rg", &mut failed, &mut meta, None).await;
        assert_eq!(failed, raw);
        assert_eq!(meta, json!({"exit_code":7}));
    }
}
