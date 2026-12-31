use super::*;
use std::time::{Duration, Instant};

// Herdr App suppresses attention only for Core children. A tab name alone
// groups the panes visually but still rings on blocked and working -> idle.
fn command(
    list: &Value,
    parent: &str,
    name: &str,
    cwd: &Path,
    argv: Vec<String>,
) -> Result<Command> {
    let (space, tab) = group(list, parent, name)?;
    let space = space["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Missing Herdr space id")?;
    let mut cmd = jcode_env::command("hc");
    // Worker results and lifetime belong to Jcode. Core must neither inject
    // notes into the composer nor kill the worker during a client reload.
    cmd.args([
        "run",
        "--bg",
        "--json",
        "--parent",
        parent,
        "--no-notify",
        "--outlive-parent",
        "--cwd",
    ])
    .arg(cwd)
    .arg("--label")
    .arg(format!("herdr.space={space}"));
    if let Some(tab) = tab {
        let id = tab["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Missing Herdr tab id")?;
        cmd.arg("--label").arg(format!("herdr.tab={id}"));
    }
    cmd.arg("--")
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

fn adopted<'a>(list: &'a Value, address: &str) -> Option<&'a Value> {
    list["spaces"]
        .as_array()?
        .iter()
        .filter(|s| s["machine"].is_null())
        .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
        .find(|tab| {
            tab["terminals"]
                .as_array()
                .is_some_and(|panes| panes.iter().any(|p| p["terminal"] == address))
        })
}

pub(super) fn launch(
    env: &[(String, String)],
    cwd: &Path,
    name: &str,
    argv: Vec<String>,
) -> Result<(String, Value)> {
    let parent = source(env).context("Missing Herdr App source")?;
    let _guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut cmd = command(&listing(env)?, parent, name, cwd, argv)?;
    apply_client_terminal_env(&mut cmd, env);
    let child = cmd.spawn()?;
    // Once dispatched the worker may already be processing its assignment.
    // Never let an unconfirmed response cause a second launch.
    let confirm = || -> Result<(String, Value)> {
        let out = child.wait_with_output()?;
        ensure!(out.status.success(), "Core did not confirm worker launch");
        let reply: Value = serde_json::from_slice(&out.stdout)?;
        ensure!(reply["parent"] == parent, "Unexpected worker parent");
        let address = reply["address"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != parent)
            .context("Missing worker address")?;
        // Core adoption is asynchronous. Wait for this exact pane before
        // releasing the creation lock or letting a late close race adoption.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(list) = listing(env)
                && let Some(tab) = adopted(&list, address)
            {
                if tab["name"] != name {
                    // The app numbers unnamed tabs. Leave a user's rename alone.
                    ensure!(
                        tab["name"]
                            .as_str()
                            .is_some_and(|s| s.parse::<usize>().is_ok())
                            && tab["terminals"].as_array().is_some_and(|ts| ts.len() == 1),
                        "Worker tab was renamed or shared"
                    );
                    let id = tab["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .context("Missing adopted tab id")?;
                    let result = app_command(env)
                        .args([
                            "do",
                            "tab.rename",
                            &json!({"id":id,"name":name}).to_string(),
                        ])
                        .output()?;
                    ensure!(result.status.success(), "Cannot name Worker tab");
                }
                return Ok((address.to_owned(), list));
            }
            ensure!(Instant::now() < deadline, "Worker pane was not adopted");
            std::thread::sleep(Duration::from_millis(70));
        }
    };
    confirm().context(HerdrRunUnconfirmed(name.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_is_a_silent_core_child_in_its_own_space() {
        let mut list = json!({"spaces":[{"id":"sp1","tabs":[{"terminals":[{"terminal":"t1"}]}]}]});
        let args = |list: &Value| {
            command(list, "t1", "workers", Path::new("."), vec!["jcode".into()])
                .unwrap()
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let first = args(&list);
        assert!(first.windows(2).any(|a| a == ["--parent", "t1"]));
        for flag in ["--no-notify", "--outlive-parent", "herdr.space=sp1"] {
            assert!(first.iter().any(|s| s == flag));
        }
        assert!(!first.iter().any(|a| a.starts_with("herdr.tab=")));
        list["spaces"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"tb2","name":"workers","terminals":[{"terminal":"t2"}]}));
        assert!(args(&list).iter().any(|s| s == "herdr.tab=tb2"));
        assert_eq!(adopted(&list, "t2").unwrap()["id"], "tb2");
        assert!(adopted(&list, "t20").is_none());
    }
}
