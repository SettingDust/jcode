//! Persistent Windows terminals. Remote and sandboxed sessions keep their own executors.
use super::{Tool, ToolContext, ToolOutput, bg::BgTool};
use crate::{background, bus::BackgroundTaskStatus, config::PtyLayout};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use jcode_tool_types::ExecutionStatus;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) struct Terminal;

pub(super) fn available(sid: &str) -> bool {
    crate::config::config().terminal.pty.enabled
        && !super::remote_exec::has_remote_worker(sid)
        && !super::remote_exec::reserved_worker_scope(sid)
        && !super::remote_exec::sandbox::selected(sid)
}

#[async_trait]
impl Tool for Terminal {
    fn name(&self) -> &str {
        "terminal"
    }
    fn description(&self) -> &str {
        "Persistent PowerShell 7 PTY. run preserves cwd and variables. One command at a time per session. Use input to submit a line to an interactive task. read, wait, list and cancel use background task IDs. Cancelling ends the shell."
    }
    fn parameters_schema(&self) -> Value {
        let mut schema = BgTool::new().parameters_schema();
        let props = schema["properties"].as_object_mut().unwrap();
        props.retain(|key, _| {
            matches!(
                key.as_str(),
                "intent"
                    | "task_ids"
                    | "status_filter"
                    | "wait_mode"
                    | "notify"
                    | "wake"
                    | "return_on_progress"
                    | "include_output_preview"
                    | "max_wait_seconds"
            )
        });
        props.insert(
            "action".into(),
            json!({"type":"string","enum":["run","input","read","wait","list","cancel"]}),
        );
        props.insert(
            "command".into(),
            json!({"type":"string","description":"PowerShell script for run"}),
        );
        props.insert(
            "text".into(),
            json!({"type":"string","description":"One line to submit to the running task"}),
        );
        props.insert("task_id".into(), json!({"type":"string"}));
        props.insert("justification".into(),json!({"type":"string","description":"Only when reissuing a command refused by the destructive gate"}));
        props.insert("wait_ms".into(),json!({"type":"integer","minimum":0,"maximum":600000,"description":"run foreground budget. Zero returns the original task immediately."}));
        schema
    }
    async fn execute(&self, mut input: Value, ctx: ToolContext) -> Result<ToolOutput> {
        let cfg = crate::config::config();
        let sid = &ctx.session_id;
        ensure!(
            available(sid),
            "Persistent terminals require a local Windows session"
        );
        let manager = background::global();
        let title = input["intent"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("Expected a nonempty intent")?
            .to_owned();
        let action = input["action"]
            .as_str()
            .context("Missing terminal action")?
            .to_owned();
        let id = input["task_id"].as_str().unwrap_or_default().to_owned();
        if !id.is_empty() {
            ensure!(manager.owned_by(sid, &id).await, "Unknown session task")
        }
        if let Some(ids) = input["task_ids"].as_array() {
            for id in ids {
                ensure!(
                    manager
                        .owned_by(sid, id.as_str().context("Invalid task ID")?)
                        .await,
                    "Unknown session task"
                )
            }
        }
        match action.as_str() {
            "run" => {
                let command = input["command"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("Missing command")?;
                let ms = match input.get("wait_ms") {
                    Some(v) => v
                        .as_u64()
                        .filter(|n| *n <= 600000)
                        .context("Invalid wait_ms")?,
                    None => match cfg.tools.auto_background_timeout_ms {
                        0 => 600000,
                        n => n.min(600000),
                    },
                };
                let cwd = ctx.working_dir.clone().unwrap_or(std::env::current_dir()?);
                let (shell, created) = manager
                    .start_terminal(sid, &ctx.tool_call_id, &cwd, command, title, |actual| {
                        super::bash::check_terminal(&input, &ctx, actual)
                    })
                    .await?;
                let layout = cfg.terminal.pty.layout;
                let env = crate::hooks::client_terminal_env();
                if created
                    && !shell.address.starts_with("local-")
                    && layout != PtyLayout::Hidden
                    && !env.is_empty()
                {
                    let session = sid.clone();
                    let address = shell.address.clone();
                    let task = shell.task.clone();
                    let tracked = crate::terminal_launch::worker_viewer(&session);
                    tokio::task::spawn_blocking(move || {
                        let (owner, worker) = match tracked {
                            Some((owner, worker)) => (owner, Some(worker)),
                            None => {
                                let parent = crate::session::Session::load_startup_stub(&session)
                                    .ok()
                                    .and_then(|s| s.parent_id);
                                let worker = parent
                                    .as_ref()
                                    .map(|_| crate::terminal_launch::track_worker_pane(&session));
                                (parent.unwrap_or(session), worker)
                            }
                        };
                        if let Err(e) = crate::terminal_launch::open_herdr_terminal(
                            &env,
                            &owner,
                            &cwd,
                            &address,
                            &task,
                            layout == PtyLayout::Separate,
                            worker,
                        ) {
                            crate::logging::warn(&format!(
                                "Could not display Herdr terminal {address}: {e}"
                            ));
                        }
                    });
                }
                let id = &shell.task;
                let mut task = manager
                    .wait(id, Duration::from_millis(ms), false)
                    .await
                    .context("Missing PTY task")?
                    .task;
                if task.status == BackgroundTaskStatus::Running {
                    task = manager
                        .update_delivery(
                            id,
                            input["notify"].as_bool().unwrap_or(true),
                            input["wake"].as_bool().unwrap_or(false),
                        )
                        .await?
                        .context("Missing PTY task")?;
                }
                let running = task.status == BackgroundTaskStatus::Running;
                let (state, outcome) = if running {
                    ("running", ExecutionStatus::Unconfirmed)
                } else if task.outcome_unknown() {
                    ("unknown", ExecutionStatus::Unconfirmed)
                } else if task.exit_code == Some(0) {
                    ("completed", ExecutionStatus::Succeeded)
                } else {
                    ("failed", ExecutionStatus::Failed)
                };
                let text = if running && ms > 0 {
                    shell.read().await.unwrap_or_default()
                } else if running {
                    String::new()
                } else {
                    manager.output(id).await.unwrap_or_default()
                };
                let result = json!({"state":state,"terminal_id":shell.address,"task_id":id,"exit_code":task.exit_code,"error":task.error,"background":running});
                Ok(ToolOutput::new(format!(
                    "{result}\n{}",
                    crate::util::truncate_str(&text, 30000)
                ))
                .with_metadata(result)
                .with_execution_status(outcome))
            }
            "input" => {
                let shell = manager.terminal_for(sid, &id).await?;
                let text = input["text"].as_str().context("Missing input text")?;
                super::bash::check_terminal(
                    &json!({"command":text,"justification":input["justification"]}),
                    &ctx,
                    &shell.cwd,
                )?;
                shell.input(text).await?;
                Ok(ToolOutput::new(format!(
                    "Input submitted to {id}. Read or wait for completion."
                ))
                .with_execution_status(ExecutionStatus::Unconfirmed))
            }
            "read" | "wait" | "list" | "cancel" => {
                if action == "read" {
                    ensure!(!id.is_empty(), "read requires task_id");
                    if let Ok(shell) = manager.terminal_for(sid, &id).await {
                        let text = shell.read().await?;
                        return Ok(ToolOutput::new(format!(
                            "Running {id}\n{}",
                            crate::util::truncate_str(&text, 30000)
                        ))
                        .with_execution_status(ExecutionStatus::Unconfirmed));
                    }
                    input["action"] = json!("output");
                }
                if action == "cancel" {
                    ensure!(!id.is_empty(), "cancel requires task_id")
                }
                input["session_only"] = json!(true);
                let result = BgTool::new().execute(input, ctx).await?;
                let outcome = result.execution_status("bg");
                Ok(result.with_execution_status(outcome))
            }
            _ => anyhow::bail!("Unknown terminal action"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{Registry, ToolExecutionMode, bash::BashTool};

    #[tokio::test]
    #[ignore = "requires hc, pwsh, isolated temp dir and terminal.pty.enabled"]
    async fn registry_round_trip() -> Result<()> {
        // The PowerShell driver lives under JCODE_HOME for the whole run.
        let _guard = crate::storage::lock_test_env();
        let registry = Registry::empty();
        registry
            .register("terminal".into(), std::sync::Arc::new(Terminal))
            .await;
        registry
            .register("bash".into(), std::sync::Arc::new(BashTool::new()))
            .await;
        registry
            .register("bg".into(), std::sync::Arc::new(BgTool::new()))
            .await;
        let session = format!("session_pty_{}", uuid::Uuid::new_v4().simple());
        let defs = registry.definitions_for_session(&session).await;
        assert_eq!(
            defs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["terminal"]
        );
        let dir = tempfile::tempdir()?;
        let invoke = |mut input: Value| {
            let ctx = ToolContext {
                session_id: session.clone(),
                message_id: "test".into(),
                tool_call_id: uuid::Uuid::new_v4().to_string(),
                working_dir: Some(dir.path().into()),
                stdin_request_tx: None,
                graceful_shutdown_signal: None,
                execution_mode: ToolExecutionMode::Direct,
            };
            input["intent"] = json!("Check Herdr terminal lifecycle");
            registry.execute("terminal", input, ctx)
        };
        let blocked =
            invoke(json!({"action":"run","command":"Remove-Item -Recurse $HOME -WhatIf"})).await;
        assert!(blocked.is_err());
        let first=invoke(json!({"action":"run","command":"$number = Read-Host 'value'; Write-Output ([int]$number+1)","wait_ms":0})).await?;
        let meta = first.metadata.context("Missing receipt")?;
        let id = &meta["task_id"];
        let address = meta["terminal_id"].as_str().context("No PTY")?;
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for action in ["kill", "rm"] {
                    let _ = std::process::Command::new("hc")
                        .args([action, &self.0])
                        .output();
                }
            }
        }
        let _cleanup = Cleanup(address.into());
        assert!(
            invoke(json!({"action":"list"}))
                .await?
                .output
                .contains(id.as_str().unwrap())
        );
        invoke(json!({"action":"input","task_id":id,"text":"41"})).await?;
        let result = invoke(json!({"action":"wait","task_id":id,"max_wait_seconds":10})).await?;
        assert_eq!(
            result.execution_status("terminal"),
            ExecutionStatus::Succeeded,
            "{result:?}"
        );
        let text = invoke(json!({"action":"read","task_id":id})).await?.output;
        assert!(text.contains("42"), "{text}");
        let next =
            invoke(json!({"action":"run","command":"cmd /c exit 7","wait_ms":10000})).await?;
        assert_eq!(
            next.execution_status("terminal"),
            ExecutionStatus::Failed,
            "{next:?}"
        );
        let last = invoke(json!({"action":"run","command":"Start-Sleep 60","wait_ms":0})).await?;
        let id = last.metadata.unwrap()["task_id"].clone();
        invoke(json!({"action":"cancel","task_id":id})).await?;
        Ok(())
    }
}
