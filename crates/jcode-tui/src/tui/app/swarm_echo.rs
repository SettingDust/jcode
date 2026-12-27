use super::remote_notifications::{completion_echo, swarm_display_full_body};
use crate::tui::DisplayMessage;

const WINDOW: usize = 32;

/// Index only unmatched cards. A second identical delivery must remain visible.
#[derive(Default)]
pub(super) struct SwarmEchoes(Vec<(usize, bool)>);

impl SwarmEchoes {
    pub(super) fn observe(
        &mut self,
        rows: &[DisplayMessage],
        row: &DisplayMessage,
        delivery: bool,
    ) -> Option<(usize, bool)> {
        if matches!(row.role.as_str(), "user" | "jarvis_user") {
            self.0.clear();
        }
        if row.role != "swarm" {
            return None;
        }
        let title = row.title.as_deref()?;
        let dm = title.starts_with("DM from ");
        if !dm && !title.starts_with("Swarm · ") {
            return None;
        }
        self.0
            .retain(|&(i, _)| i < rows.len() && rows.len() - i <= WINDOW);
        for (slot, &(i, previous_delivery)) in self.0.iter().enumerate() {
            let previous = &rows[i];
            if previous.role != "swarm" || previous.title != row.title {
                continue;
            }
            let replace = if dm {
                if delivery == previous_delivery
                    || swarm_display_full_body(&previous.content)
                        != swarm_display_full_body(&row.content)
                {
                    continue;
                }
                previous_delivery
            } else if completion_echo(previous, row) {
                false
            } else if completion_echo(row, previous) {
                true
            } else {
                continue;
            };
            self.0.remove(slot);
            return Some((i, replace));
        }
        self.0.push((rows.len(), delivery));
        None
    }
}

/// Capture provenance before raw model deliveries become ordinary swarm cards.
/// Compact in place, keeping the original position and the richer notification.
pub(super) fn normalize_history(rows: &mut Vec<DisplayMessage>) {
    let mut echoes = SwarmEchoes::default();
    let mut kept = 0;
    for read in 0..rows.len() {
        let delivery = rows[read].role != "swarm";
        super::remote_notifications::normalize_swarm_delivery_messages(&mut rows[read..=read]);
        if let Some((index, replace)) = echoes.observe(&rows[..kept], &rows[read], delivery) {
            if replace {
                rows.swap(index, read);
            }
        } else {
            rows.swap(kept, read);
            kept += 1;
        }
    }
    rows.truncate(kept);
}
