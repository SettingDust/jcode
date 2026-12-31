use super::*;
use std::collections::HashMap;
use std::fs::{self, File};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

#[derive(Default)]
struct Group {
    owner: Option<String>,
    host: Option<Host>,
    finished: bool,
    restored: bool,
}
#[derive(Clone)]
pub struct WorkerPane(Arc<Mutex<Group>>);
static GROUPS: LazyLock<Mutex<HashMap<String, Arc<Mutex<Group>>>>> =
    LazyLock::new(Default::default);

#[derive(Clone, Debug, PartialEq)]
struct Host {
    generation: String,
    owner: String,
    home: String,
    parent: String,
    address: String,
    ids: [String; 3],
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .map(str::to_owned)
}

fn identity(list: &Value, address: &str, name: Option<&str>) -> Option<[String; 3]> {
    let mut found = None;
    for space in list["spaces"]
        .as_array()?
        .iter()
        .filter(|s| s["machine"].is_null())
    {
        for tab in space["tabs"].as_array()? {
            for pane in tab["terminals"].as_array()? {
                if pane["terminal"] != address {
                    continue;
                }
                if found.is_some() || name.is_some_and(|n| tab["name"] != n) {
                    return None;
                }
                found = Some([text(&space["id"])?, text(&tab["id"])?, text(&pane["pane"])?]);
            }
        }
    }
    found
}

impl Host {
    fn record(&self, session: &str) -> Value {
        json!({
         "version":1, "session":session, "generation": self.generation,
         "owner":self.owner, "home":self.home, "parent":self.parent,
         "address":self.address, "ids":self.ids
        })
    }
    fn decode(session: &str, v: &Value) -> Option<Self> {
        if v["version"] != 1 || v["session"] != session {
            return None;
        }
        let ids = &v["ids"];
        let host = Self {
            generation: text(&v["generation"])?,
            owner: text(&v["owner"])?,
            home: text(&v["home"])?,
            parent: text(&v["parent"])?,
            address: text(&v["address"])?,
            ids: [text(&ids[0])?, text(&ids[1])?, text(&ids[2])?],
        };
        (host.address != host.parent
            && host.address.starts_with('t')
            && host.address.len() > 1
            && host.address.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(host)
    }
    fn env(&self) -> [(String, String); 2] {
        [
            ("HERDR_APP_HOME".into(), self.home.clone()),
            ("HC_TERMINAL_ID".into(), self.parent.clone()),
        ]
    }
    fn core(&self) -> Option<Value> {
        let mut cmd = jcode_env::command("hc");
        apply_client_terminal_env(&mut cmd, &self.env());
        let out = cmd
            .args(["get", &self.address, "--json"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    }
    fn conflicts(&self, new: &Host) -> bool {
        self != new
            && self.home == new.home
            && (self.address == new.address || self.ids[2] == new.ids[2])
    }
    fn matches(&self, core: &Value) -> bool {
        core["address"] == self.address && core["parent"] == self.parent
    }
    fn owns(&self, list: &Value) -> bool {
        identity(list, &self.address, Some(&title(&self.owner))).as_ref() == Some(&self.ids)
    }
    fn verified(&self) -> bool {
        self.core().is_some_and(|v| self.matches(&v))
            && listing(&self.env()).is_ok_and(|list| self.owns(&list))
    }
    fn close(&self, session: &str) -> bool {
        let _guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        if !self.verified() {
            return false;
        }
        // Serialize the final comparison and close with publication of a new host.
        let store = Store::open(session, false);
        if store
            .as_ref()
            .and_then(|s| s.load(session))
            .is_some_and(|new| self.conflicts(&new))
        {
            return true;
        }
        let closed = app_command(&self.env())
            .args(["do", "pane.close", &json!({"pane":self.ids[2]}).to_string()])
            .output()
            .is_ok_and(|out| out.status.success());
        if closed && let Some(s) = store {
            s.forget(session, self);
        }
        closed
    }
}

// Keep the lock file stable across atomic replacements and overlapping servers.
struct Store {
    path: PathBuf,
    _lock: File,
}
impl Store {
    fn open(session: &str, create: bool) -> Option<Self> {
        let root = jcode_env::var_os("JCODE_HOME")
            .map(PathBuf::from)
            .or_else(|| jcode_env::home_dir().map(|p| p.join(".jcode")))?;
        Self::at(&root.join("herdr-hosts"), session, create)
    }
    fn at(dir: &Path, session: &str, create: bool) -> Option<Self> {
        if session.is_empty()
            || session.len() > 180
            || !session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        if create {
            fs::create_dir_all(dir).ok()?;
        }
        let path = dir.join(format!("worker-{session}.json"));
        if !create && !path.is_file() {
            return None;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .ok()?;
        lock.lock().ok()?;
        Some(Self { path, _lock: lock })
    }
    fn load(&self, session: &str) -> Option<Host> {
        Host::decode(
            session,
            &serde_json::from_slice(&fs::read(&self.path).ok()?).ok()?,
        )
    }
    fn save(&self, session: &str, host: &Host) -> std::io::Result<()> {
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, host.record(session).to_string())?;
        fs::rename(tmp, &self.path)
    }
    fn forget(&self, session: &str, host: &Host) {
        if self.load(session).as_ref() == Some(host) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn restore(session: &str) -> Arc<Mutex<Group>> {
    let host = Store::open(session, false).and_then(|store| store.load(session));
    Arc::new(Mutex::new(Group {
        owner: host.as_ref().map(|h| h.owner.clone()),
        host,
        finished: false,
        restored: true,
    }))
}
pub fn track_worker_pane(session: &str) -> WorkerPane {
    WorkerPane(
        GROUPS
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_insert_with(|| restore(session))
            .clone(),
    )
}
pub fn worker_viewer(session: &str) -> Option<(String, WorkerPane)> {
    let mut groups = GROUPS.lock().unwrap();
    let group = groups
        .get(session)
        .cloned()
        .unwrap_or_else(|| restore(session));
    let (owner, check) = {
        let state = group.lock().unwrap();
        (
            state.owner.clone()?,
            state.restored.then(|| state.host.clone()).flatten(),
        )
    };
    if let Some(host) = check {
        drop(groups);
        if !host.verified() {
            return None;
        }
        groups = GROUPS.lock().unwrap();
        if groups
            .get(session)
            .is_some_and(|current| !Arc::ptr_eq(current, &group))
            || Store::open(session, false)?.load(session)? != host
        {
            return None;
        }
        group.lock().unwrap().restored = false;
    }
    groups.insert(session.to_owned(), group.clone());
    Some((owner, WorkerPane(group)))
}

pub(super) fn begin_host(session: &str, owner: &str) -> WorkerPane {
    let mut groups = GROUPS.lock().unwrap();
    let group = Arc::new(Mutex::new(Group {
        owner: Some(owner.to_owned()),
        ..Group::default()
    }));
    let old = groups
        .insert(session.to_owned(), group.clone())
        .unwrap_or_else(|| restore(session));
    finish(session, &old);
    WorkerPane(group)
}
impl WorkerPane {
    pub(super) fn register_host(
        self,
        session: &str,
        env: &[(String, String)],
        address: String,
        list: &Value,
    ) {
        let Some(ids) = identity(list, &address, None) else {
            return;
        };
        let Some(parent) = source(env) else {
            return;
        };
        let mut group = self.0.lock().unwrap();
        let Some(owner) = group.owner.clone() else {
            return;
        };
        let Some((_, home)) = env
            .iter()
            .find(|(k, v)| k == "HERDR_APP_HOME" && !v.trim().is_empty())
        else {
            return;
        };
        let generation = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let host = Host {
            generation,
            owner,
            home: home.clone(),
            parent: parent.to_owned(),
            address,
            ids,
        };
        if group.finished {
            retire(session, host);
            return;
        }
        if let Some(store) = Store::open(session, true) {
            let _ = store.save(session, &host);
        }
        group.host = Some(host);
    }
    pub fn host_exited(&self) -> bool {
        let host = self.0.lock().unwrap().host.clone();
        host.is_some_and(|h| {
            h.core()
                .is_some_and(|v| h.matches(&v) && v["state"] == "finished")
        })
    }
}
fn retire(session: &str, host: Host) {
    let session = session.to_owned();
    std::thread::spawn(move || {
        for delay in [0, 150, 500, 1500] {
            std::thread::sleep(Duration::from_millis(delay));
            if host.close(&session) {
                break;
            }
        }
    });
}
fn finish(session: &str, group: &Mutex<Group>) {
    let mut group = group.lock().unwrap();
    group.finished = true;
    if let Some(host) = group.host.take() {
        retire(session, host);
    }
}
pub fn close_worker_panes(session: &str) {
    let mut groups = GROUPS.lock().unwrap();
    let group = groups.remove(session).unwrap_or_else(|| restore(session));
    finish(session, &group);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> Host {
        Host {
            generation: "one".into(),
            owner: "parent".into(),
            home: "home".into(),
            parent: "t1".into(),
            address: "t9".into(),
            ids: ["space".into(), "tab".into(), "owned".into()],
        }
    }
    #[test]
    fn reload_and_late_cleanup_preserve_new_generation() {
        let dir = std::env::temp_dir().join(format!(
            "jcode-host-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let session = "session_worker";
        let old = host();
        assert!(Store::at(&dir, "../worker", true).is_none());
        Store::at(&dir, session, true)
            .unwrap()
            .save(session, &old)
            .unwrap();
        let store = Store::at(&dir, session, false).unwrap();
        assert_eq!(store.load(session), Some(old.clone()));
        assert_eq!(store.load("another"), None);
        let mut new = old.clone();
        new.generation = "two".into();
        assert!(old.conflicts(&new));
        store.save(session, &new).unwrap();
        store.forget(session, &old);
        assert_eq!(store.load(session), Some(new.clone()));
        store.forget(session, &new);
        assert!(!store.path.exists());
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn exact_local_child_only() {
        let h = host();
        let list = json!({"spaces":[{"id":"space","tabs":[{"id":"tab","name":title(&h.owner),"active":true,"terminals":[{"terminal":"t8","pane":"other"},{"terminal":"t9","pane":"owned"}]}]}]});
        assert!(h.owns(&list));
        assert!(h.matches(&json!({"address":"t9","parent":"t1"})));
        assert!(!h.matches(&json!({"address":"t9","parent":"t2"})));
        assert!(!h.matches(&json!({"address":"t8","parent":"t1"})));
        for path in [
            "/spaces/0/id",
            "/spaces/0/tabs/0/id",
            "/spaces/0/tabs/0/name",
            "/spaces/0/tabs/0/terminals/1/terminal",
            "/spaces/0/tabs/0/terminals/1/pane",
        ] {
            let mut changed = list.clone();
            *changed.pointer_mut(path).unwrap() = json!("other");
            assert!(!h.owns(&changed), "{path}");
        }
        let mut remote = list.clone();
        remote["spaces"][0]["machine"] = json!("remote");
        assert!(!h.owns(&remote));
        let mut duplicate = list.clone();
        duplicate["spaces"][0]["tabs"][0]["terminals"][0]["terminal"] = json!("t9");
        assert!(!h.owns(&duplicate));
    }
    #[test]
    fn late_registration_stays_with_finished_generation() {
        // Deliberately invalid on disk so this test only uses the in-memory registry.
        let session = "test/late";
        let launch = begin_host(session, "first");
        let (_, late) = worker_viewer(session).unwrap();
        let next = begin_host(session, "second");
        assert!(Arc::ptr_eq(&late.0, &launch.0));
        assert!(late.0.lock().unwrap().finished);
        assert!(!next.0.lock().unwrap().finished);
        assert_eq!(worker_viewer(session).unwrap().0, "second");
        close_worker_panes(session);
    }
}
