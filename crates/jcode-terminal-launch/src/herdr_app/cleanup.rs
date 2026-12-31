use super::*;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

// Register before the blocking open. If completion wins, the late viewer
// closes itself instead of leaving an unowned pane behind.
#[derive(Default)]
struct Group {
    owner: Option<String>,
    host: Option<String>,
    finished: bool,
    panes: Vec<Pane>,
}
struct Pane {
    env: Vec<(String, String)>,
    name: String,
    address: String,
}
#[derive(Clone)]
pub struct WorkerPane(Arc<Mutex<Group>>);
static GROUPS: LazyLock<Mutex<HashMap<String, Arc<Mutex<Group>>>>> =
    LazyLock::new(Default::default);
pub fn track_worker_pane(session: &str) -> WorkerPane {
    WorkerPane(
        GROUPS
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_default()
            .clone(),
    )
}
pub fn worker_viewer(session: &str) -> Option<(String, WorkerPane)> {
    let handle = WorkerPane(GROUPS.lock().unwrap().get(session)?.clone());
    let owner = handle.0.lock().unwrap().owner.clone()?;
    Some((owner, handle))
}
impl WorkerPane {
    pub(super) fn set_host(&self, address: &str) {
        self.0.lock().unwrap().host = Some(address.to_owned());
    }

    /// Only a positive receipt for this child counts. A failed query isn't an exit.
    pub fn host_exited(&self) -> bool {
        let (env, address) = {
            let group = self.0.lock().unwrap();
            let Some(pane) = group
                .panes
                .iter()
                .find(|p| Some(&p.address) == group.host.as_ref())
            else {
                return false;
            };
            (pane.env.clone(), pane.address.clone())
        };
        let mut cmd = jcode_env::command("hc");
        apply_client_terminal_env(&mut cmd, &env);
        let Ok(out) = cmd
            .args(["get", &address, "--json"])
            .stdin(Stdio::null())
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&out.stdout) else {
            return false;
        };
        record["address"] == address
            && record["state"] == "finished"
            && source(&env).is_some_and(|parent| record["parent"] == parent)
    }

    pub(super) fn set_owner(&self, owner: &str) {
        self.0.lock().unwrap().owner = Some(owner.to_owned());
    }
    pub(super) fn opened(self, env: &[(String, String)], name: String, address: String) {
        let pane = Pane {
            env: env.to_vec(),
            name,
            address,
        };
        let mut group = self.0.lock().unwrap();
        if group.finished {
            drop(group);
            pane.close()
        } else {
            group.panes.push(pane)
        }
    }
}
pub fn close_worker_panes(session: &str) {
    let Some(group) = GROUPS.lock().unwrap().remove(session) else {
        return;
    };
    let mut group = group.lock().unwrap();
    group.finished = true;
    let panes = std::mem::take(&mut group.panes);
    drop(group);
    if !panes.is_empty() {
        std::thread::spawn(move || {
            for pane in panes {
                pane.close()
            }
        });
    }
}
impl Pane {
    fn target<'a>(&self, list: &'a Value) -> Option<&'a str> {
        list["spaces"]
            .as_array()?
            .iter()
            .filter(|s| s["machine"].is_null())
            .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
            .filter(|t| t["name"] == self.name)
            .flat_map(|t| t["terminals"].as_array().into_iter().flatten())
            .find(|p| p["terminal"] == self.address)?["pane"]
            .as_str()
            .filter(|id| !id.is_empty())
    }
    fn close(self) {
        let cli = || {
            let mut cmd = jcode_env::command("herdr-app");
            apply_client_terminal_env(&mut cmd, &self.env);
            cmd.stdin(Stdio::null());
            cmd
        };
        let Ok(out) = cli().arg("ls").output() else {
            return;
        };
        if !out.status.success() {
            return;
        }
        let Ok(list) = serde_json::from_slice(&out.stdout) else {
            return;
        };
        if let Some(pane) = self.target(&list) {
            // Closing the last pane removes its tab. Never close a whole tab by name.
            let _ = cli()
                .args(["do", "pane.close", &json!({"pane":pane}).to_string()])
                .output();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closes_only_owned_pane_even_in_focused_tab() {
        let mut p = Pane {
            env: vec![],
            name: "Workers · dog · 0123456789".into(),
            address: "t9".into(),
        };
        let list = json!({"spaces":[{"tabs":[{"name":p.name,"active":true,"terminals":[{"terminal":"t8","pane":"other"},{"terminal":"t9","pane":"owned"}]}]}]});
        assert_eq!(p.target(&list), Some("owned"));
        p.name = "other".into();
        assert_eq!(p.target(&list), None);
    }
    #[test]
    fn late_open_belongs_to_finished_generation() {
        let launch = track_worker_pane("late");
        launch.set_owner("parent");
        let (owner, late) = worker_viewer("late").unwrap();
        close_worker_panes("late");
        let next = track_worker_pane("late");
        next.set_owner("new-parent");
        let (current_owner, current) = worker_viewer("late").unwrap();
        assert_eq!(owner, "parent");
        assert_eq!(current_owner, "new-parent");
        assert!(Arc::ptr_eq(&late.0, &launch.0));
        assert!(Arc::ptr_eq(&current.0, &next.0));
        assert!(!Arc::ptr_eq(&late.0, &current.0));
        assert!(late.0.lock().unwrap().finished);
        assert!(!next.0.lock().unwrap().finished);
        close_worker_panes("late");
    }
}
