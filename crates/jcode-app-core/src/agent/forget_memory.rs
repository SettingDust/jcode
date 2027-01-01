use crate::memory_graph::{GRAPH_VERSION, MemoryGraph};
use crate::memory_types::{TrustLevel, is_skill_memory};
use std::path::Path;

/// The caller must also check the agent's per-instance memory switch, which
/// isn't stored on Session. Never infer a project from the process cwd.
pub(super) fn covered(session: &crate::session::Session, text: &str) -> bool {
    if session.is_debug
        || session.parent_id.is_some()
        || text.trim().is_empty()
        || !crate::config::config().features.memory
        || !crate::memory::memory_runtime_active()
    {
        return false;
    }
    let Ok(root) = crate::storage::jcode_dir() else {
        return false;
    };
    let project = match session.working_dir.as_deref() {
        None => None,
        Some(dir) => {
            let dir = Path::new(dir);
            if !dir.is_absolute() || !dir.is_dir() {
                return false;
            }
            let Ok(path) = crate::memory::project_memory_file(dir) else {
                return false;
            };
            Some(path)
        }
    };
    stored(&root.join("memory/global.json"), project.as_deref(), text)
}

fn stored(global: &Path, project: Option<&Path>, text: &str) -> bool {
    let mut found = false;
    for path in project.into_iter().chain(std::iter::once(global)) {
        // Manager loads may migrate legacy data or write normalized graphs.
        // Backup recovery could also resurrect a previously removed entry.
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        };
        let Ok(graph) = serde_json::from_slice::<MemoryGraph>(&bytes) else {
            return false;
        };
        if graph.graph_version != GRAPH_VERSION {
            return false;
        }
        found |= graph.memories.iter().any(|(id, entry)| {
            !id.trim().is_empty()
                && id == &entry.id
                && entry.active
                && entry.superseded_by.is_none()
                && !is_skill_memory(entry)
                && !matches!(entry.trust, TrustLevel::Low)
                && entry.confidence > 0.0
                && entry.confidence <= 1.0
                && entry.content == text
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryCategory, MemoryEntry};

    fn save(path: &Path, graph: &MemoryGraph) {
        std::fs::write(path, serde_json::to_vec(graph).unwrap()).unwrap();
    }

    #[test]
    fn only_exact_content_in_selected_stores_counts() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("global.json");
        let project = dir.path().join("project.json");
        let other = dir.path().join("other.json");
        let mut graph = MemoryGraph::new();
        let mut entry = MemoryEntry::new(MemoryCategory::Preference, "Use Rust\n请保留格式");
        entry.tags.push("tag-only".into());
        graph.add_memory(entry);
        save(&project, &graph);
        let text = "Use Rust\n请保留格式";
        assert!(stored(&global, Some(&project), text));
        assert!(!stored(&global, None, text));
        assert!(!stored(&global, Some(&other), text));
        for query in [
            "Use Rust",
            "use rust\n请保留格式",
            "tag-only",
            "Use Rust\n请保留格式 ",
        ] {
            assert!(!stored(&global, Some(&project), query));
        }
        save(&global, &graph);
        assert!(stored(&global, None, text));
        std::fs::write(&project, b"{").unwrap();
        assert!(!stored(&global, Some(&project), text));
        assert_eq!(std::fs::read(&project).unwrap(), b"{");
    }

    #[test]
    fn rejects_unusable_entries_and_unknown_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.json");
        let mut graph = MemoryGraph::new();
        for text in ["inactive", "replaced", "skill", "inferred", "expired"] {
            let mut entry = MemoryEntry::new(MemoryCategory::Fact, text);
            match text {
                "inactive" => entry.active = false,
                "replaced" => entry.superseded_by = Some("next".into()),
                "skill" => entry.source = Some("skill_registry".into()),
                "inferred" => entry.trust = TrustLevel::Low,
                _ => entry.confidence = 0.0,
            }
            graph.add_memory(entry);
        }
        save(&path, &graph);
        for entry in graph.memories.values() {
            assert!(!stored(&path, None, &entry.content));
        }
        graph.add_memory(MemoryEntry::new(MemoryCategory::Fact, "exact"));
        graph.graph_version = GRAPH_VERSION + 1;
        save(&path, &graph);
        assert!(!stored(&path, None, "exact"));
    }
}
