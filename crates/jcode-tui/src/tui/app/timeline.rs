use crate::todo::{TodoItem, TodoPlan};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::time::Instant;

#[derive(Default)]
pub(super) struct State {
    pub task_panel: Option<crate::tui::TimelineTasks>,
    pub browser: super::timeline_live::Browser,
    pub expanded: bool,
    pub disabled: bool,
    pub checked: Option<Instant>,
    pub progress: Option<u8>,
    pub title: String,
    pub label: String,
    pub view: crate::tui::TimelineView,
    pub segments: [f64; 4],
    pub owners: HashMap<String, String>,
    session: Option<String>,
    changes: HashMap<String, (String, String)>,
}

// A phase owns the same fraction before and after a step is subdivided.
// Within a phase, split its share equally among non-cancelled items.
fn progress(items: &[TodoItem], running: &[crate::tui::ui::TodoCardBackgroundTask]) -> [f64; 4] {
    let mut phases = BTreeMap::new();
    for t in items.iter().filter(|t| t.status != "cancelled") {
        let counts = phases.entry(t.stage).or_insert([0usize; 4]);
        counts[match marker(t, running) {
            "●" => 0,
            "◉" => 1,
            "!" => 2,
            _ => 3,
        }] += 1;
    }
    let mut fractions = [0.; 4];
    for counts in phases.values() {
        let total = counts.iter().sum::<usize>() * phases.len();
        for (fraction, count) in fractions.iter_mut().zip(counts) {
            *fraction += *count as f64 / total as f64;
        }
    }
    fractions
}

fn marker(t: &TodoItem, running: &[crate::tui::ui::TodoCardBackgroundTask]) -> &'static str {
    match t.status.as_str() {
        "completed" => "●",
        "cancelled" => "×",
        _ if !t.blocked_by.is_empty()
            || crate::todo::todo_requires_user_auth(t)
            || running
                .iter()
                .any(|task| t.waiting_on.contains(&task.task_id)) =>
        {
            "!"
        }
        "in_progress" => "◉",
        _ => "◇",
    }
}
fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(super) fn append_details(out: &mut String, goals: &[crate::todo::TodoGoal], plan: &TodoPlan) {
    for goal in goals {
        let group = goal.group.as_deref().unwrap_or("Verification");
        if let Some(evidence) = goal
            .stopping_evidence
            .as_ref()
            .or(goal.feedback_loop.as_ref())
        {
            let _ = write!(out, "\n◆ {} · {}", clean(group), clean(evidence));
        }
        if let Some(reason) = &goal.cannot_complete {
            let _ = write!(out, "\n! {}", clean(reason));
        }
    }
    for note in plan
        .future_work
        .iter()
        .filter(|note| note.promoted_in.is_none())
    {
        let _ = write!(out, "\n◇ Follow-up · {}", clean(&note.name));
    }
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
        self.segments = progress(items, running);
        self.progress = if self.segments[1..].iter().any(|v| *v > 0.) {
            Some(((self.segments[0] * 100.).round() as u8).min(99))
        } else if self.segments[0] > 0. {
            Some(100)
        } else {
            None
        };
        let clock = chrono::Local::now().format("%H:%M").to_string();
        let mut out = String::new();
        let mut current = String::new();
        let mut future = String::new();
        let mut changes = HashMap::new();
        for (index, t) in items.iter().enumerate() {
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
            let mark = marker(t, running);
            let dest = match mark {
                "●" | "×" => &mut out,
                "!" | "◉" => &mut current,
                _ => &mut future,
            };
            if self.expanded {
                let _ = writeln!(dest, "{mark} {label}  · t{}", index + 1);
            } else {
                let _ = writeln!(dest, "{mark} {label}");
            }
            if mark == "!" {
                if let Some(auth) = &t.requires_user_auth {
                    let _ = writeln!(dest, "│ Needs your login · {}", clean(&auth.reason));
                } else if running
                    .iter()
                    .any(|task| t.waiting_on.contains(&task.task_id))
                {
                    let _ = writeln!(
                        dest,
                        "│ {}",
                        clean(
                            t.waiting_reason
                                .as_deref()
                                .unwrap_or("Waiting for background work")
                        )
                    );
                    for task in running
                        .iter()
                        .filter(|task| t.waiting_on.contains(&task.task_id))
                    {
                        if let Some(percent) = task.percent {
                            let _ = writeln!(dest, "│ {} · {percent:.0}%", clean(&task.label));
                        }
                    }
                } else {
                    let _ = writeln!(dest, "│ Blocked by {}", clean(&t.blocked_by.join(", ")));
                }
            }
            if self.expanded || mark == "◉" {
                if let Some(group) = &t.group {
                    let _ = writeln!(dest, "│ {}", clean(group));
                }
                if let Some(owner) = t.assigned_to.as_deref().filter(|s| *s != "@self") {
                    let _ = writeln!(
                        dest,
                        "│ ↳ {}",
                        clean(self.owners.get(owner).map(String::as_str).unwrap_or(owner))
                    );
                }
            }
            if self.expanded
                && let Some(details) = &t.details
            {
                let _ = writeln!(dest, "│ {}", clean(details));
            }
        }
        self.changes = changes;
        if !out.is_empty() {
            out.insert_str(0, "◆ Completed\n");
        }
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
