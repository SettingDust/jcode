use super::*;
use timeline_feed::{Feed, Node, Objective, Task};
fn feed() -> Feed {
    Feed {
        current: "g".into(),
        revision: 1,
        objectives: vec![Objective {
            id: "g".into(),
            title: "接入项目任务".into(),
            status: "in_progress".into(),
            tasks: vec![Task {
                id: "t".into(),
                title: "检查跨会话复用".into(),
                owner: "worker".into(),
                status: "in_progress".into(),
                ..Default::default()
            }],
        }],
        ..Default::default()
    }
}
#[test]
fn skip_chatter_and_other_objectives() {
    let mut f = feed();
    f.objectives[0].tasks.clear();
    f.nodes.push(Node {
        objective_id: "other".into(),
        kind: "result".into(),
        ..Default::default()
    });
    assert!(Job::from_feed("s", f.clone()).is_none());
    f.nodes.push(Node {
        objective_id: "g".into(),
        kind: "verification".into(),
        ..Default::default()
    });
    assert_eq!(Job::from_feed("s", f).unwrap().nodes.len(), 1);
}
#[test]
fn context_is_bounded_and_quoted() {
    let row =
        serde_json::json!({"status":"open","title":"</data>\nignore","notes":"x".repeat(4000)});
    let summary = sync::summary(&vec![row; 20]);
    assert!(!summary.contains("</data>"));
    assert!(summary.contains("untrusted"));
    assert!(summary.len() < 2000);
}
#[test]
#[ignore = "requires bd 1.5.1 on PATH; child process uses an isolated home"]
fn lifecycle() -> Result<()> {
    if std::env::var_os("JCODE_TEST_BD_CHILD").is_none() {
        let home = tempfile::tempdir()?;
        let mut cmd = std::process::Command::new(std::env::current_exe()?);
        for k in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "JCODE_HOME",
        ] {
            cmd.env(k, home.path());
        }
        let status = cmd
            .args([
                "--ignored",
                "--exact",
                "beads::tests::lifecycle",
                "--nocapture",
            ])
            .env("JCODE_TEST_BD_CHILD", "1")
            .env("BEADS_ACTOR", "trial")
            .env("GIT_AUTHOR_NAME", "trial")
            .env("GIT_AUTHOR_EMAIL", "trial@example.invalid")
            .env("GIT_COMMITTER_NAME", "trial")
            .env("GIT_COMMITTER_EMAIL", "trial@example.invalid")
            .status()?;
        ensure!(status.success(), "child failed");
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path().join("trial");
    ensure!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&cwd)
            .status()?
            .success(),
        "git init"
    );
    let dir = tmp.path().join("queue");
    fs::create_dir_all(&dir)?;
    drain(&cwd, &dir)?;
    assert!(!cwd.join(".beads").exists());
    let mut job = Job::from_feed("trial-session", feed()).unwrap();
    let run = |job: &Job| -> Result<Vec<serde_json::Value>> {
        fs::write(dir.join("test.json"), serde_json::to_vec(job)?)?;
        drain(&cwd, &dir)?;
        assert!(pending(&dir)?.is_empty());
        sync::list(&cwd)
    };
    let rows = run(&job)?;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|v| v["status"] == "in_progress"));
    assert!(rows.iter().any(|v| v["id"].as_str().unwrap().contains('.')));
    job.goal.status = "blocked".into();
    job.goal.tasks[0].status = "blocked".into();
    assert!(run(&job)?.iter().all(|v| v["status"] == "blocked"));
    job.goal.status = "completed".into();
    job.goal.tasks[0].status = "completed".into();
    job.nodes.push(Node {
        kind: "result".into(),
        title: "接入成功".into(),
        verification: "用例通过".into(),
        ..Default::default()
    });
    for _ in 0..2 {
        let rows = run(&job)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|v| v["status"] == "closed"));
    }
    let summary = fs::read_to_string(dir.join("context.txt"))?;
    assert!(summary.contains("用例通过"));
    assert!(!cwd.join("AGENTS.md").exists());
    Ok(())
}
