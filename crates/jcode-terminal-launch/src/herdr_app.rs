//! Herdr App uses herdr-core terminal addresses, unlike the Herdr TUI socket.
use super::*;
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use std::sync::Mutex;

mod argv;

pub(super) fn source(env: &[(String, String)]) -> Option<&str> {
    let get = |key: &str| {
        env.iter()
            .find(|(k, v)| k == key && !v.trim().is_empty())
            .map(|(_, v)| v.as_str())
    };
    get("HERDR_APP_HOME")?;
    get("HC_TERMINAL_ID")
}

fn title(id: &str) -> String {
    let name = id
        .strip_prefix("session_")
        .unwrap_or(id)
        .split('_')
        .next()
        .unwrap_or(id);
    let suffix = id
        .chars()
        .rev()
        .take(10)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("Workers · {name} · {suffix}")
}

fn group<'a>(list: &'a Value, source: &str, name: &str) -> Result<(&'a Value, Option<&'a Value>)> {
    let space = list["spaces"]
        .as_array()
        .context("Missing Herdr spaces")?
        .iter()
        .find(|s| {
            s["machine"].is_null()
                && s["tabs"].as_array().is_some_and(|tabs| {
                    tabs.iter().any(|t| {
                        t["terminals"]
                            .as_array()
                            .is_some_and(|ts| ts.iter().any(|m| m["terminal"] == source))
                    })
                })
        })
        .context("Herdr App does not own this terminal")?;
    let tabs = space["tabs"].as_array().context("Missing Herdr tabs")?;
    let mut matches = tabs.iter().filter(|tab| tab["name"] == name);
    if let Some(tab) = matches.next() {
        ensure!(matches.next().is_none(), "Ambiguous worker tab");
        let panes = tab["terminals"]
            .as_array()
            .context("Missing worker terminals")?;
        ensure!(
            !panes.is_empty() && !panes.iter().any(|p| p["terminal"] == source),
            "Invalid worker tab"
        );
        Ok((space, Some(tab)))
    } else {
        Ok((space, None))
    }
}

fn placement(
    list: &Value,
    source: &str,
    name: &str,
    argv: Vec<String>,
    cwd: &Path,
) -> Result<(&'static str, Value)> {
    let (space, tab) = group(list, source, name)?;
    if let Some(tab) = tab {
        let panes = tab["terminals"]
            .as_array()
            .context("Missing worker terminals")?;
        // Split the next unsplit leaf at this depth, alternating columns and rows.
        // Herdr lists panes in visual tree order, including the newly inserted pane.
        let depth = panes.len().ilog2();
        let index = (panes.len() - (1 << depth)) * 2;
        let pane = panes[index]["pane"]
            .as_str()
            .filter(|p| !p.is_empty())
            .context("Missing worker pane")?;
        let direction = if depth % 2 == 0 { "right" } else { "down" };
        Ok((
            "pane.split",
            json!({"pane":pane,"direction":direction,"argv":argv}),
        ))
    } else {
        let id = space["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("Missing Herdr space id")?;
        Ok((
            "tab.new",
            json!({"name":name,"space":id,"focus":false,"folder":cwd,"argv":argv}),
        ))
    }
}

pub(super) fn spawn(command: &TerminalCommand, cwd: &Path) -> Result<bool> {
    let env = &command.client_terminal_env;
    let coordinator = command
        .extra_env
        .iter()
        .find(|(k, v)| k == "JCODE_SPAWN_COORDINATOR_SESSION_ID" && !v.is_empty())
        .context("Missing coordinator")?;
    let name = title(&coordinator.1);
    let worker = command.session_id.as_deref().map(track_worker_pane);
    if let Some(handle) = &worker {
        handle.set_owner(&coordinator.1);
    }
    let address = child::launch(env, cwd, &name, argv::worker_argv(command, cwd))?;
    if let Some(handle) = worker {
        handle.set_host(&address);
        handle.opened(env, name, address);
    }
    Ok(true)
}

mod child;
mod cleanup;
pub use cleanup::{WorkerPane, close_worker_panes, track_worker_pane, worker_viewer};

fn viewer_title(coordinator: &str, separate: bool) -> String {
    let name = title(coordinator);
    if separate {
        name.replacen("Workers", "Terminals", 1)
    } else {
        name
    }
}

/// Only the observer belongs to the pane. Closing it must not kill the PTY.
pub fn open_herdr_terminal(
    env: &[(String, String)],
    coordinator: &str,
    cwd: &Path,
    terminal: &str,
    task: &str,
    separate: bool,
    worker: Option<WorkerPane>,
) -> Result<String> {
    ensure!(
        terminal
            .strip_prefix('t')
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())),
        "Expected local Core terminal address"
    );
    ensure!(
        task.len() == 32 && task.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid task"
    );
    let name = viewer_title(coordinator, separate);
    let address = open(
        env,
        cwd,
        name.clone(),
        vec![
            std::env::current_exe()?.to_string_lossy().into_owned(),
            "__pty-view".into(),
            task.into(),
            std::env::var("JCODE_HOME").unwrap_or_default(),
        ],
    )?;
    if let Some(worker) = worker {
        worker.opened(env, name, address.clone());
    }
    Ok(address)
}

// Opening a worker and its PTY viewer must agree on the same tab.
static OPEN: Mutex<()> = Mutex::new(());

fn app_command(env: &[(String, String)]) -> Command {
    let mut cmd = jcode_env::command("herdr-app");
    apply_client_terminal_env(&mut cmd, env);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn listing(env: &[(String, String)]) -> Result<Value> {
    let out = app_command(env).arg("ls").output()?;
    ensure!(out.status.success(), "Cannot list Herdr App tabs");
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn open(env: &[(String, String)], cwd: &Path, name: String, argv: Vec<String>) -> Result<String> {
    let src = source(env).context("Missing Herdr App source")?;
    let _guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let (action, args) = placement(&listing(env)?, src, &name, argv, cwd)?;
    let child = app_command(env)
        .args(["do", action, &args.to_string()])
        .spawn()?;
    // Once dispatched, never start a second copy just because the reply was lost.
    let response = child
        .wait_with_output()
        .context(HerdrRunUnconfirmed(name.clone()))?;
    let reply: Value =
        serde_json::from_slice(&response.stdout).context(HerdrRunUnconfirmed(name.clone()))?;
    if !response.status.success()
        || !reply["terminal"]
            .as_str()
            .is_some_and(|t| !t.is_empty() && t != src)
    {
        return Err(HerdrRunUnconfirmed(name).into());
    }
    Ok(reply["terminal"].as_str().unwrap().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(tabs: Value, name: &str) -> Result<(&'static str, Value)> {
        let list = json!({"spaces":[{"id":"other","tabs":[{"name":name,"terminals":[{"terminal":"t0","pane":"wrong"}]}]},{"id":"project","tabs":tabs}]});
        placement(
            &list,
            "t1",
            name,
            vec!["jcode".into()],
            Path::new("project"),
        )
    }
    #[test]
    fn requires_client_app_and_terminal() {
        let mut env = vec![("HC_TERMINAL_ID".into(), "t1".into())];
        assert!(!is_herdr_worker_client(&env));
        env.push(("HERDR_APP_HOME".into(), "home".into()));
        assert!(is_herdr_worker_client(&env));
        assert!(!is_herdr_worker_client(&env[1..]));
    }
    #[test]
    fn background_tab_belongs_to_the_coordinator_in_its_source_space() {
        let a = title("session_foo_123_abcdef123456");
        let b = title("session_foo_124_abcdef123457");
        assert_eq!(viewer_title("session_foo_123_abcdef123456", false), a);
        let separate = viewer_title("session_foo_123_abcdef123456", true);
        assert!(separate.starts_with("Terminals · foo · "));
        assert!(open_herdr_terminal(&[], "foo", Path::new("."), "--help", "", true, None).is_err());
        let tabs = json!([{"name":"main","terminals":[{"terminal":"t1"}]},{"name":a,"terminals":[{"terminal":"t2","pane":"p2"}]}]);
        assert_eq!(request(tabs.clone(), &separate).unwrap().0, "tab.new");
        let (action, args) = request(tabs.clone(), &b).unwrap();
        assert_eq!(action, "tab.new");
        assert_eq!(args["space"], "project");
        assert_eq!(args["focus"], false);
        assert_eq!(args["name"], b);
        let (action, args) = request(tabs, &a).unwrap();
        assert_eq!(action, "pane.split");
        assert_eq!(args["pane"], "p2");
    }
    #[test]
    fn balances_splits_and_never_targets_parent() {
        let mut panes = vec![json!({"terminal":"t2","pane":"a"})];
        for (index, (target, direction)) in
            [("a", "right"), ("a", "down"), ("b", "down"), ("a", "right")]
                .into_iter()
                .enumerate()
        {
            let (_, args) = request(
                json!([{"terminals":[{"terminal":"t1"}]},{"name":"workers","terminals":panes}]),
                "workers",
            )
            .unwrap();
            assert_eq!(args["direction"], direction);
            assert_eq!(args["pane"], target);
            let pos = panes.iter().position(|p| p["pane"] == target).unwrap();
            panes.insert(
                pos + 1,
                json!({"terminal":"worker","pane":(["b","c","d","e"][index])}),
            );
        }
        assert!(request(json!([]), "workers").is_err());
        assert!(
            request(
                json!([{"name":"workers","terminals":[{"terminal":"t1","pane":"p"}]}]),
                "workers"
            )
            .is_err()
        );
    }
}
