use super::*;
use anyhow::{Context, ensure};

/// The CLI started, so an error may mean only the acknowledgement was lost.
#[derive(Debug)]
pub struct HerdrRunUnconfirmed(pub String);

impl std::fmt::Display for HerdrRunUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Herdr could not confirm worker launch in {}. Check that pane before retrying",
            self.0
        )
    }
}
impl std::error::Error for HerdrRunUnconfirmed {}

pub fn is_herdr_client(env: &[(String, String)]) -> bool {
    env.iter().any(|(k, v)| k == "HERDR_ENV" && v == "1")
        && env
            .iter()
            .any(|(k, v)| k == "HERDR_PANE_ID" && pane_workspace(v).is_some())
}

fn pane_workspace(id: &str) -> Option<&str> {
    let (workspace, pane) = id.split_once(":p")?;
    workspace.strip_prefix('w')?.parse::<u64>().ok()?;
    pane.parse::<u64>().ok()?;
    Some(workspace)
}

fn root_pane(response: &[u8], source: &str, workspace: &str) -> Result<String> {
    let json: serde_json::Value = serde_json::from_slice(response)?;
    ensure!(json["error"].is_null(), "Herdr rejected tab creation");
    let pane = json
        .pointer("/result/root_pane/pane_id")
        .and_then(|id| id.as_str())
        .context("Missing Herdr root pane")?;
    ensure!(
        pane != source && pane_workspace(pane) == Some(workspace),
        "Unexpected Herdr root pane"
    );
    Ok(pane.to_owned())
}

#[cfg(unix)]
fn run_line(command: &TerminalCommand) -> String {
    format!("{} && exit", shell_command(&command_parts(command)))
}

#[cfg(not(unix))]
fn run_line(command: &TerminalCommand) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    // Only ASCII tokens reach the interactive shell (cmd or PowerShell).
    let args = command_parts_without_runtime(command)
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(" ");
    let mut script = String::new();
    if !command.runtime_env.is_empty() {
        for key in ["JCODE_API_SOCKET", "JCODE_NO_AUTO_UPDATE"] {
            if !command.runtime_env.iter().any(|(name, _)| name == key) {
                script.push_str(&format!("$env:{key}=$null;"));
            }
        }
    }
    script.push_str(&format!("& {args}; exit $LASTEXITCODE"));
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    format!("powershell.exe -NoProfile -EncodedCommand {encoded}")
}

pub fn spawn(command: &TerminalCommand, cwd: &Path) -> Result<bool> {
    let env = &command.client_terminal_env;
    if command.kind.as_deref() == Some("swarm-agent") && herdr_app::source(env).is_some() {
        return herdr_app::spawn(command, cwd);
    }
    let get = |key| terminal_env_value(env, key);
    let source = get("HERDR_PANE_ID").context("Missing Herdr source pane")?;
    let workspace = pane_workspace(&source).context("Invalid Herdr source pane")?;
    ensure!(
        get("HERDR_WORKSPACE_ID").is_none_or(|id| id == workspace),
        "Inconsistent Herdr workspace"
    );
    let binary = get("HERDR_BIN_PATH").unwrap_or_else(|| "herdr".into());
    let cli = || {
        let mut cmd = jcode_env::command(&binary);
        if !env.is_empty() {
            apply_client_terminal_env(&mut cmd, env);
        }
        cmd.current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    };
    let mut create = cli();
    create
        .args(["tab", "create", "--workspace", workspace, "--cwd"])
        .arg(cwd)
        .args([
            "--label",
            command.title.as_deref().unwrap_or("jcode"),
            "--no-focus",
        ]);
    if command.fresh_spawn {
        create.args(["--env", "JCODE_FRESH_SPAWN=1"]);
    }
    #[cfg(not(unix))]
    for (key, value) in &command.runtime_env {
        if RUNTIME_ENV_VARS.contains(&key.as_str()) {
            create.arg("--env").arg(format!("{key}={value}"));
        }
    }
    let output = create.output()?;
    ensure!(output.status.success(), "Herdr tab create failed");
    let pane = root_pane(&output.stdout, &source, workspace)?;
    let child = cli()
        .args(["pane", "run", &pane, &run_line(command)])
        .spawn()?;
    let output = child
        .wait_with_output()
        .context(HerdrRunUnconfirmed(pane.clone()))?;
    if !output.status.success() {
        return Err(HerdrRunUnconfirmed(pane).into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accept_created_root_in_source_workspace() {
        for id in ["w2:p1", "w1:p1", "", "w2:p2", "bad"] {
            let response = serde_json::json!({"result":{"pane":{"pane_id":"w2:p9"},"root_pane":{"pane_id":id}}});
            let result = root_pane(response.to_string().as_bytes(), "w2:p1", "w2");
            assert_eq!(result.ok().as_deref(), (id == "w2:p2").then_some(id));
        }
        assert!(root_pane(br#"{"result":{"pane":{"pane_id":"w2:p9"}}}"#, "w2:p1", "w2").is_err());
    }
    #[cfg(windows)]
    #[test]
    fn windows_shell_receives_encoded_arguments() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let line = run_line(&TerminalCommand::new(
            r"C:\工具 Apps\jcode.exe",
            vec!["a'b & %x%".into()],
        ));
        let bytes = STANDARD
            .decode(
                line.strip_prefix("powershell.exe -NoProfile -EncodedCommand ")
                    .unwrap(),
            )
            .unwrap();
        let units = bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<Vec<_>>();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            r"& 'C:\工具 Apps\jcode.exe' 'a''b & %x%'; exit $LASTEXITCODE"
        );
    }
}
