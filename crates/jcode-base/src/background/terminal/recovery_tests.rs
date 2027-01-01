use super::*;

#[tokio::test]
#[ignore = "requires Windows ConPTY and pwsh"]
async fn conpty_receipt_survives_owner_transfer() -> Result<()> {
    if std::env::var_os("JCODE_TEST_PTY_HOME").is_none() {
        let home = tempfile::tempdir()?;
        let status = tokio::process::Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "conpty_receipt_survives_owner_transfer",
                "--nocapture",
            ])
            .env("JCODE_TEST_PTY_HOME", "1")
            .env("JCODE_HOME", home.path())
            .status()
            .await?;
        ensure!(status.success(), "isolated terminal failed");
        return Ok(());
    }
    let dir = root()?;
    let tasks = dir.join("tasks");
    std::fs::create_dir_all(&tasks)?;
    let manager = BackgroundTaskManager::with_output_dir(tasks);
    let session = "pty-recovery-test";
    if let Ok(id) = std::env::var("JCODE_TEST_ADOPT_PTY") {
        // A sweep and an unrelated session must leave the live owner's exit alone.
        manager.sweep().await;
        manager.resume_session_terminals("other").await?;
        manager.resume_session_terminals(session).await?;
        assert_eq!(
            manager.status(&id).await.unwrap().status,
            BackgroundTaskStatus::Running
        );
        crate::storage::register_active_pid(session, std::process::id());
        manager.resume_session_terminals(session).await?;
        let task = manager.status(&id).await.unwrap();
        assert_eq!(task.exit_code, Some(37), "{task:?}");
        assert_eq!(task.task_id, id);
        assert!(!manager.cancel(&id).await?);
        assert!(
            manager
                .output(&id)
                .await
                .unwrap()
                .contains("original-output")
        );
        assert!(
            manager
                .persisted_detached_running_tasks_for_session(session)
                .is_empty()
        );
        // Simulate a writer arriving while the receipt lock is held.
        let guard = manager.lock_terminal_update(&id).await?.unwrap();
        let update = manager.update_delivery(&id, true, false);
        tokio::pin!(update);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut update)
                .await
                .is_err()
        );
        drop(guard);
        assert_eq!(update.await?.unwrap().exit_code, Some(37));
        manager.resume_session_terminals(session).await?;
        assert_eq!(manager.status(&id).await.unwrap().exit_code, Some(37));
        return Ok(());
    }

    let token = Uuid::new_v4().simple().to_string();
    let id = Uuid::new_v4().simple().to_string();
    let cwd = tempfile::tempdir()?;
    let shell = Shell {
        address: format!("local-{token}"),
        cwd: cwd.path().into(),
        task: id.clone(),
        token: token.clone(),
    };
    crate::storage::write_text_secret(&dir.join("driver-v1.ps1"), include_str!("../terminal.ps1"))?;
    crate::storage::write_json_secret(&dir.join(format!("{id}.shell")), &shell)?;
    let info = BackgroundTaskInfo {
        task_id: id.clone(),
        output_file: manager.output_path_for(&id),
        status_file: manager.status_path_for(&id),
    };
    manager
        .register_detached_task(
            &info,
            "terminal",
            None,
            session,
            0,
            &Utc::now().to_rfc3339(),
            true,
            false,
        )
        .await;
    assert!(manager.detached.lock().unwrap().is_empty());
    assert_eq!(
        manager
            .persisted_detached_running_tasks_for_session(session)
            .len(),
        1
    );
    let host = shell.clone();
    let thread = std::thread::spawn(move || native::serve(&host.token, &host.cwd));
    struct Shutdown(PathBuf);
    impl Drop for Shutdown {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, []);
        }
    }
    let shutdown = Shutdown(dir.join(format!("{token}.kill")));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !dir.join(format!("{token}.ready")).exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    crate::storage::write_text_secret(
        &dir.join(format!("{id}.pending")),
        "Add-Content runs.txt once; Write-Output original-output; cmd /c exit 37; exit $LASTEXITCODE",
    )?;
    hc(&["send", &shell.address, &id]).await?;
    tokio::time::timeout(Duration::from_secs(15), async {
        while shell.receipt_code()?.is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let status = tokio::process::Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "conpty_receipt_survives_owner_transfer",
            "--nocapture",
        ])
        .env("JCODE_TEST_ADOPT_PTY", &id)
        .status()
        .await?;
    drop(shutdown);
    thread.join().unwrap()?;
    assert!(status.success());
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("runs.txt"))?.trim(),
        "once"
    );
    Ok(())
}
