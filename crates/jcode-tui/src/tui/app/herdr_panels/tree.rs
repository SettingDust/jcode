use super::{App, Path, SyncSender, Value, json, publish, safe_id};
use std::path::PathBuf;

impl App {
    pub(crate) fn poll_herdr_tree(&mut self) {
        let panels = self.herdr_panels.get_mut();
        if let Some(rx) = &panels.tree_commands
            && let Ok(action) = rx.try_recv()
            && action["session"]
                .as_str()
                .is_some_and(|id| Some(id) == self.active_client_session_id())
        {
            self.send_tree_command(action);
        }
    }
}

pub(super) struct Bridge {
    command: PathBuf,
    tx: SyncSender<Value>,
    parts: Vec<PathBuf>,
    revision: String,
}

impl Bridge {
    pub(super) fn new(dir: &Path, id: &str, tx: SyncSender<Value>) -> Self {
        let command = dir.join(format!("{id}.tree-command.json"));
        // Terminal addresses are reused after a restart.
        let _ = std::fs::remove_file(&command);
        Self {
            command,
            tx,
            parts: Vec::new(),
            revision: String::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        for part in self.parts.drain(..) {
            let _ = std::fs::remove_file(part);
        }
        self.revision.clear();
    }

    pub(super) fn sync(&mut self, data: &mut Value, snapshot: Option<&Value>) {
        if let Ok(raw) = std::fs::read(&self.command)
            && std::fs::remove_file(&self.command).is_ok()
            && let Ok(action) = serde_json::from_slice::<Value>(&raw)
            && action["session"] == data["context"]["session"]
        {
            let _ = self.tx.try_send(action);
        }
        let tree = snapshot.unwrap_or(&Value::Null);
        let Some(revision) = tree["revision"].as_str().filter(|s| safe_id(s)) else {
            self.clear();
            return;
        };
        if revision != self.revision {
            self.clear();
            let Ok(raw) = serde_json::to_string(tree) else {
                return;
            };
            // The desktop SDK caps each read at 1 MiB. Allow for JSON escaping.
            let mut rest = raw.as_str();
            if rest.len() > 384 * 1024 {
                while !rest.is_empty() {
                    let end = rest.floor_char_boundary(384 * 1024);
                    let (chunk, tail) = rest.split_at(end);
                    let path = self
                        .command
                        .with_extension("")
                        .with_extension(format!("tree-{revision}-{}.json", self.parts.len()));
                    if publish(&path, &mut Vec::new(), &json!(chunk)).is_err() {
                        self.clear();
                        data["tree"] = json!({"error":"无法写入会话树"});
                        return;
                    }
                    self.parts.push(path);
                    rest = tail;
                }
            }
            self.revision = revision.to_owned();
        }
        if self.parts.is_empty() {
            data["tree"] = tree.clone();
        } else {
            data["tree"] = json!({"session":tree["session"],"revision":revision,"parts":self.parts.len(),"error":tree["error"]});
        }
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn herdr_tree_split_unicode_and_session_binding() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut bridge = Bridge::new(dir.path(), "t1", tx);
        let tree = json!({"session":"s","revision":"ab","entries":["中文".repeat(90000)]});
        let mut data = json!({"context":{"session":"s"},"tree":tree});
        std::fs::write(&bridge.command, br#"{"op":"drop","session":"other"}"#).unwrap();
        bridge.sync(&mut data, Some(&tree));
        assert!(rx.try_recv().is_err());
        assert_eq!(data["tree"]["parts"], 2);
        let mut raw = String::new();
        for i in 0..2 {
            let path = dir.path().join(format!("t1.tree-ab-{i}.json"));
            raw.push_str(&serde_json::from_slice::<String>(&std::fs::read(path).unwrap()).unwrap());
        }
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), tree);
        drop(bridge);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
