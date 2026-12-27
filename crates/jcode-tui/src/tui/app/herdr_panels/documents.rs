use super::{App, Arc, AtomicBool, Ordering, Path, Value, cleanup, json};
use crate::side_panel::{
    SidePanelPage, SidePanelPageFormat, SidePanelPageSource, SidePanelSnapshot,
};
use std::path::PathBuf;

// Herdr's readTextFile accepts at most 1 MiB per file. Keep documents out
// of the frequent Timeline/Context reads and never export paths or PDF bytes.
const LIMIT: usize = 1024 * 1024;

fn supported(page: &SidePanelPage) -> bool {
    page.source != SidePanelPageSource::Ephemeral && page.format == SidePanelPageFormat::Markdown
}

impl App {
    pub(in crate::tui::app) fn herdr_document_focused(&self) -> bool {
        self.side_panel.focused_page().is_some_and(supported)
            && self
                .herdr_panels
                .try_borrow()
                .is_ok_and(|p| p.enabled() && p.documents.load(Ordering::Acquire))
    }
}

pub(super) fn capture(snapshot: &SidePanelSnapshot, session: &str) -> Option<Value> {
    if crate::tui::is_ssh_remote() {
        return None;
    }
    let mut pages = Vec::new();
    let mut remaining = LIMIT;
    for page in snapshot.pages.iter().filter(|p| supported(p)) {
        remaining = remaining.checked_sub(page.content.len() + page.title.len() + page.id.len())?;
        pages.push(json!({"id":page.id,"title":page.title,"content":page.content}));
    }
    if pages.is_empty() {
        return None;
    }
    let focus = snapshot
        .focused_page()
        .filter(|p| supported(p))
        .map(|p| &p.id);
    Some(
        json!({"documents": {"session":session, "focus_revision":snapshot.focus_revision,
        "focused_page_id":focus, "pages":pages}}),
    )
}

pub(super) struct Writer {
    marker: PathBuf,
    path: PathBuf,
    previous: Vec<u8>,
    available: Arc<AtomicBool>,
}

impl Writer {
    pub(super) fn new(dir: &Path, id: &str, available: Arc<AtomicBool>) -> Self {
        Self {
            marker: dir.join("documents"),
            path: dir.join(format!("{id}.documents.json")),
            previous: Vec::new(),
            available,
        }
    }

    pub(super) fn clear(&mut self) {
        self.available.store(false, Ordering::Release);
        cleanup(&self.path, &mut self.previous);
    }

    pub(super) fn attach(&mut self, data: &mut Value, pages: Option<Value>) {
        let Some(pages) = pages.filter(|_| self.marker.is_file()) else {
            self.clear();
            return;
        };
        let Ok(bytes) = serde_json::to_vec(&pages) else {
            self.clear();
            return;
        };
        if bytes.len() > LIMIT
            || super::publish_bytes(&self.path, &mut self.previous, bytes).is_err()
        {
            self.clear();
            return;
        }
        let doc = &pages["documents"];
        if let Some(id) = doc["focused_page_id"].as_str() {
            data["documentFocus"] = json!([doc["session"], doc["focus_revision"], id]);
        }
        self.available.store(true, Ordering::Release);
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::TuiState;

    #[test]
    fn only_published_documents_replace_the_terminal_pane() {
        let mut app = App::new_for_remote(None);
        let dir = tempfile::tempdir().unwrap();
        let panels = app.herdr_panels.get_mut();
        panels.enabled.store(true, Ordering::Relaxed);
        let mut writer = Writer::new(dir.path(), "t1", panels.documents.clone());
        let mut data = json!({});
        app.side_panel = SidePanelSnapshot {
            focus_revision: 7,
            focused_page_id: Some("a".into()),
            pages: vec![
                SidePanelPage {
                    id: "a".into(),
                    title: "Title".into(),
                    content: "# Notes".into(),
                    file_path: "private".into(),
                    ..Default::default()
                },
                SidePanelPage {
                    id: "b".into(),
                    format: SidePanelPageFormat::Pdf,
                    pdf_data: Some("secret".into()),
                    ..Default::default()
                },
                SidePanelPage {
                    id: "c".into(),
                    source: SidePanelPageSource::Ephemeral,
                    ..Default::default()
                },
            ],
        };
        writer.attach(&mut data, capture(&app.side_panel, "s1"));
        assert!(app.side_panel().focused_page().is_some());
        std::fs::write(&writer.marker, "").unwrap();
        writer.attach(&mut data, capture(&app.side_panel, "s1"));
        assert_eq!(data["documentFocus"], json!(["s1", 7, "a"]));
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&writer.path).unwrap()).unwrap()["documents"]
                ["pages"],
            json!([{"id":"a","title":"Title","content":"# Notes"}])
        );
        assert!(app.side_panel().focused_page().is_none());
        app.toggle_side_panel();
        assert_eq!(
            app.herdr_panels.borrow().panel_action.unwrap().0,
            "documents"
        );
        app.side_panel.focused_page_id = Some("b".into());
        assert_eq!(app.side_panel().focused_page().unwrap().id, "b");
        app.side_panel.focused_page_id = Some("a".into());
        app.side_panel.pages[0].content = "\n".repeat(LIMIT / 2);
        writer.attach(&mut data, capture(&app.side_panel, "s1"));
        assert!(!writer.path.exists());
        assert!(app.side_panel().focused_page().is_some());
    }
}
