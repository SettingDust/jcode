use crate::todo::{TodoItem, TodoPlan};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::time::Instant;

#[derive(Default)]
pub(super) struct State {
    pub expanded: bool,
    pub disabled: bool,
    pub checked: Option<Instant>,
    pub progress: Option<u8>,
    pub title: String,
    session: Option<String>,
    changes: HashMap<String, (String, String)>,
}

// A phase owns the same fraction before and after a step is subdivided.
// Within a phase, split its share equally among non-cancelled items.
fn progress(items: &[TodoItem]) -> Option<u8> {
    let mut phases = BTreeMap::new();
    for t in items.iter().filter(|t| t.status != "cancelled") {
        let (done, total) = phases.entry(t.stage).or_insert((0usize, 0usize));
        *total += 1;
        *done += usize::from(t.status == "completed");
    }
    if phases.is_empty() {
        return None;
    }
    if phases.values().all(|(done, total)| done == total) {
        return Some(100);
    }
    let pct = phases
        .values()
        .map(|&(a, b)| a as f64 / b as f64)
        .sum::<f64>()
        * 100.0
        / phases.len() as f64;
    Some((pct.round() as u8).min(99))
}
fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
impl State {
    pub fn project(
        &mut self,
        session: Option<&str>,
        items: &[TodoItem],
        plan: &TodoPlan,
        history: &[(String, String)],
        running: &[crate::tui::ui::TodoCardBackgroundTask],
    ) -> String {
        if self.session.as_deref() != session {
            self.session = session.map(str::to_owned);
            self.changes.clear();
        }
        self.title = clean(
            plan.title
                .as_deref()
                .or(plan.user_intention.as_deref())
                .unwrap_or("Session progress"),
        );
        self.progress = progress(items);
        let clock = chrono::Local::now().format("%H:%M").to_string();
        let mut out = String::new();
        let mut current = String::new();
        let mut future = String::new();
        let mut changes = HashMap::new();
        for t in items {
            let time = match self.changes.get(&t.id) {
                Some((status, when)) if status == &t.status => when.clone(),
                Some(_) => clock.clone(),
                None => String::new(),
            };
            changes.insert(t.id.clone(), (t.status.clone(), time.clone()));
            let label = if time.is_empty() {
                clean(&t.content)
            } else {
                format!("{time}  {}", clean(&t.content))
            };
            let waiting = t
                .waiting_on
                .iter()
                .any(|id| running.iter().any(|task| &task.task_id == id));
            let blocked =
                !t.blocked_by.is_empty() || crate::todo::todo_requires_user_auth(t) || waiting;
            let (dest, mark) = match t.status.as_str() {
                "completed" => (&mut out, "●"),
                "cancelled" => (&mut out, "×"),
                _ if blocked => (&mut current, "!"),
                "in_progress" => (&mut current, "◉"),
                _ => (&mut future, "◇"),
            };
            let _ = writeln!(dest, "{mark} {label}");
            if mark == "!" {
                if let Some(auth) = &t.requires_user_auth {
                    let _ = writeln!(dest, "│ Needs your login · {}", clean(&auth.reason));
                } else if waiting {
                    let _ = writeln!(
                        dest,
                        "│ {}",
                        clean(
                            t.waiting_reason
                                .as_deref()
                                .unwrap_or("Waiting for background work")
                        )
                    );
                } else {
                    let _ = writeln!(dest, "│ Blocked by {}", clean(&t.blocked_by.join(", ")));
                }
            }
            if self.expanded || mark == "◉" {
                if let Some(group) = &t.group {
                    let _ = writeln!(dest, "│ {}", clean(group));
                }
                if let Some(owner) = t.assigned_to.as_deref().filter(|s| *s != "@self") {
                    let _ = writeln!(dest, "│ ↳ {}", clean(owner));
                }
            }
            if self.expanded
                && let Some(details) = &t.details
            {
                let _ = writeln!(dest, "│ {}", clean(details));
            }
        }
        self.changes = changes;
        if !history.is_empty() {
            let start = if self.expanded {
                0
            } else {
                history.len().saturating_sub(3)
            };
            let _ = writeln!(
                out,
                "◆ Recent activity · {}/{}",
                history.len() - start,
                history.len()
            );
            for (time, s) in &history[start..] {
                let _ = writeln!(out, "│ {}", clean(&format!("{time} {s}")));
            }
        }
        if current.is_empty() && future.is_empty() {
            out.push_str(match self.progress {
                Some(100) => "◆ Plan complete",
                _ => "◆ No active plan",
            });
        } else {
            out.push_str("─ NOW\n");
            out.push_str(&current);
            if !future.is_empty() {
                out.push_str("┊ NEXT\n");
                out.push_str(&future);
            }
        }
        out
    }
}
