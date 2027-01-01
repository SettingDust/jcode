use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Tree {
    nodes: BTreeMap<String, Node>,
    roots: Vec<String>,
    #[serde(default)]
    pub(super) tiers: BTreeMap<String, u8>,
    #[serde(default)]
    frozen: String,
    #[serde(default)]
    frozen_end: usize,
    #[serde(default)]
    next_id: usize,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Node {
    level: u8,
    start: usize,
    end: usize,
    layers: [String; 4],
    #[serde(default)]
    meta: tiers::Metadata,
    children: Vec<String>,
}

impl Tree {
    pub(super) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(super) fn suggestions(&self) -> Vec<(usize, usize, tiers::Retention)> {
        self.roots
            .iter()
            .filter_map(|id| {
                let n = self.nodes.get(id)?;
                let action = n.meta.retention;
                (n.level == 1
                    && n.children.is_empty()
                    && action != tiers::Retention::Keep
                    && !n.meta.protected()
                    && (!n.meta.has_preference() || action == tiers::Retention::Memorized))
                    .then_some((n.start, n.end, action))
            })
            .collect()
    }

    pub(super) fn p2(&self, start: usize, end: usize) -> Option<&str> {
        self.nodes
            .values()
            .find(|n| n.start == start && n.end == end && n.level == 1)
            .map(|n| n.layers[1].as_str())
    }

    // Keep surviving node IDs stable. Never recycle removed IDs or retain
    // ancestor digests, frozen text or evidence offsets from the old tree.
    pub(super) fn rewrite(
        &mut self,
        changes: &HashMap<(usize, usize), Option<String>>,
    ) -> Option<usize> {
        let mut out = Self {
            next_id: self.next_id.max(self.nodes.len()),
            ..Default::default()
        };
        let mut cursor = 0;
        let mut count = 0;
        for id in self.units() {
            let mut node = self.nodes.get(id)?.clone();
            if node.start != cursor || node.end <= cursor {
                return None;
            }
            cursor = node.end;
            let width = match changes.get(&(node.start, node.end)) {
                Some(None) => continue,
                Some(Some(summary)) => {
                    node.layers = std::array::from_fn(|_| summary.clone());
                    node.meta = Default::default();
                    2
                }
                None => node.end - node.start,
            };
            node.start = count;
            count += width;
            node.end = count;
            node.children.clear();
            node.level = 1;
            out.roots.push(id.to_owned());
            out.nodes.insert(id.to_owned(), node);
        }
        *self = out;
        Some(count)
    }

    fn insert(&mut self, node: Node) -> String {
        self.next_id = self.next_id.max(self.len()) + 1;
        while self.nodes.contains_key(&format!("n{}", self.next_id)) {
            self.next_id += 1;
        }
        let id = format!("n{}", self.next_id);
        self.nodes.insert(id.clone(), node);
        id
    }

    pub(super) fn push(&mut self, start: usize, end: usize, digest: tiers::Digest) {
        let id = self.insert(Node {
            level: 1,
            start,
            end,
            layers: digest.layers,
            meta: digest.meta,
            children: vec![],
        });
        self.roots.push(id);
    }

    // Descend only through exact partitions. A missing child falls back to its
    // nearest complete ancestor, never a mixture of that ancestor and its leaves.
    fn expand<'a>(&'a self, id: &'a str, out: &mut Vec<&'a str>) {
        let node = &self.nodes[id];
        let mut cursor = node.start;
        if node.level > 1
            && !node.children.is_empty()
            && node.children.iter().all(|child| {
                let Some(n) = self.nodes.get(child) else {
                    return false;
                };
                if n.level != node.level - 1 || n.start != cursor || n.end <= cursor {
                    return false;
                }
                cursor = n.end;
                true
            })
            && cursor == node.end
        {
            for child in &node.children {
                self.expand(child, out);
            }
        } else {
            out.push(id);
        }
    }

    fn units(&self) -> Vec<&str> {
        let mut ids = Vec::new();
        for id in &self.roots {
            self.expand(id, &mut ids);
        }
        ids
    }

    pub(super) fn references(&self) -> String {
        let ids = self.units();
        let mut rows = Vec::new();
        for &id in ids.iter().rev().take(4) {
            let n = &self.nodes[id];
            let gist: String = n.layers[3].chars().take(400).collect();
            rows.push(format!("{} {gist}", n.header(id)));
        }
        rows.reverse();
        rows.join("\n")
    }

    pub(super) fn truncate_from(&mut self, start: usize) -> bool {
        let Some(end) = self
            .roots
            .last()
            .and_then(|id| self.nodes.get(id))
            .map(|n| n.end)
        else {
            return self.roots.is_empty() && start == 0;
        };
        self.replace_range(start, end, None)
    }

    pub(super) fn splice(&mut self, start: usize, end: usize, replacement: Tree) -> bool {
        if start >= end
            || !replacement.valid(end)
            || replacement.nodes[&replacement.roots[0]].start != start
        {
            return false;
        }
        self.replace_range(start, end, Some(replacement))
    }

    fn replace_range(&mut self, start: usize, end: usize, replacement: Option<Tree>) -> bool {
        let Some(last) = self.roots.last().and_then(|id| self.nodes.get(id)) else {
            return false;
        };
        let covered = last.end;
        if !self.valid(covered) || start > end || end > covered {
            return false;
        }
        let ids = self.units();
        let boundary = |pos| {
            if pos == covered {
                Some(ids.len())
            } else {
                ids.iter().position(|id| self.nodes[*id].start == pos)
            }
        };
        let (Some(lo), Some(hi)) = (boundary(start), boundary(end)) else {
            return false;
        };
        if lo == hi {
            return true;
        }
        let mut roots: Vec<String> = ids.into_iter().map(str::to_owned).collect();
        let mut added = Vec::new();
        self.next_id = self.next_id.max(self.len());
        if let Some(tree) = replacement {
            for id in tree.units() {
                let mut n = tree.nodes[id].clone();
                n.children.clear();
                n.level = 1;
                added.push(self.insert(n));
            }
        }
        // Retire overlapping ancestors as well as the old leaves.
        let removed: std::collections::HashSet<_> = roots.splice(lo..hi, added).collect();
        let keep: std::collections::HashSet<_> = roots.iter().map(String::as_str).collect();
        self.nodes
            .retain(|id, n| keep.contains(id.as_str()) || n.end <= start || n.start >= end);
        self.tiers.retain(|id, _| !removed.contains(id));
        self.roots = roots;
        if start < self.frozen_end {
            self.frozen.clear();
            self.frozen_end = 0;
            self.tiers.clear();
        }
        true
    }

    pub(super) fn anchors(&self) -> String {
        let ids = self.units();
        let mut seen = std::collections::HashSet::new();
        let mut state = Vec::new();
        for &id in ids.iter().rev() {
            for anchor in self.nodes[id].meta.active_anchors() {
                if seen.insert(anchor) {
                    state.push(format!("[{id}] {anchor}"));
                }
            }
        }
        state.join("\n")
    }

    pub(super) fn frozen_len(&self) -> usize {
        self.frozen.len()
    }

    pub(super) fn adaptive(
        &mut self,
        budget: usize,
        freeze: bool,
        decay: bool,
        archive: bool,
    ) -> (String, String) {
        let ids = self.units();
        let split = if freeze {
            0
        } else {
            ids.partition_point(|id| self.nodes[*id].end <= self.frozen_end)
        };
        let remaining = if freeze || self.frozen.is_empty() {
            budget
        } else {
            budget.saturating_sub(self.frozen.len() + "\n[M1]\n".len())
        };
        let (text, selected) = self.select(&ids[split..], remaining, decay, archive);
        let end = ids.last().map_or(0, |id| self.nodes[*id].end);
        if freeze {
            self.frozen_end = end;
            self.frozen = text;
            self.tiers = selected;
            (self.frozen.clone(), String::new())
        } else {
            self.tiers.extend(selected);
            (self.frozen.clone(), text)
        }
    }

    fn select(
        &self,
        ids: &[&str],
        budget: usize,
        decay: bool,
        archive: bool,
    ) -> (String, BTreeMap<String, u8>) {
        let limit = if archive { 5 } else { 4 };
        let mut rows = Vec::with_capacity(ids.len());
        for (i, &id) in ids.iter().enumerate() {
            let node = &self.nodes[id];
            let header = node.header(id);
            let overhead = header.len() + 2; // body and row separators
            let mut costs = [0; 5];
            for (cost, body) in costs.iter_mut().zip(&node.layers) {
                *cost = overhead + body.len();
            }
            rows.push(Row {
                header,
                costs,
                importance: match node.meta.importance {
                    0 => 50,
                    x => x.min(100),
                },
                age: ids.len() - i - 1,
                // Missing metadata prevents eviction by age alone.
                ceiling: if node.meta.importance == 0 { 4 } else { limit },
                tier: 1,
            });
        }
        let natural = rows
            .iter()
            .map(|r| r.cost(r.choose(decay, 1.0)))
            .sum::<usize>();
        let pressure = (natural.saturating_sub(1) as f64 / budget.max(1) as f64).max(0.1);
        let mut used = 0usize;
        for row in &mut rows {
            row.tier = row.choose(decay, pressure);
            used += row.cost(row.tier);
        }
        let mut order: Vec<_> = (0..rows.len()).collect();
        order.sort_unstable_by_key(|&i| (rows[i].importance, i));
        for i in order {
            let row = &mut rows[i];
            while used.saturating_sub(1) > budget && row.tier < limit {
                used -= row.cost(row.tier);
                row.tier += 1;
                used += row.cost(row.tier);
            }
        }
        let mut selected = BTreeMap::new();
        let mut output = Vec::new();
        for (&id, row) in ids.iter().zip(rows) {
            selected.insert(id.to_owned(), row.tier);
            if row.tier < 5 {
                let body = &self.nodes[id].layers[row.tier as usize - 1];
                output.push(format!("{}\n{body}", row.header));
            }
        }
        (output.join("\n"), selected)
    }

    pub(super) fn valid(&self, covered: usize) -> bool {
        let mut prev = None;
        for id in &self.roots {
            let Some(node) = self.nodes.get(id) else {
                return false;
            };
            if node.start >= node.end
                || prev.is_some_and(|e| e != node.start)
                || !(1..=3).contains(&node.level)
            {
                return false;
            }
            prev = Some(node.end);
        }
        prev == Some(covered)
    }
}

struct Row {
    header: String,
    costs: [usize; 5],
    importance: u8,
    age: usize,
    ceiling: u8,
    tier: u8,
}

impl Row {
    fn cost(&self, tier: u8) -> usize {
        self.costs[tier as usize - 1]
    }

    fn choose(&self, decay: bool, pressure: f64) -> u8 {
        if decay {
            natural_tier(self.age, self.importance, pressure).min(self.ceiling)
        } else {
            1
        }
    }
}

fn natural_tier(age: usize, importance: u8, pressure: f64) -> u8 {
    let half_life = 24.0 * 2_f64.powf((importance as f64 - 50.0) / 25.0);
    let z = age as f64 * pressure / half_life;
    1 + [0.201, 0.729, 1.322, 2.587].partition_point(|&threshold| threshold <= z) as u8
}

impl Node {
    fn header(&self, id: &str) -> String {
        format!(
            "[L{} {id} messages {}..{}; local records from 1]",
            self.level,
            self.start + 1,
            self.end
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layers() -> tiers::Digest {
        tiers::Digest {
            meta: Default::default(),
            layers: ["约束证据详情", "约束证据", "约束证", "约束"].map(String::from),
        }
    }

    #[test]
    fn adaptive_curve_and_budget() {
        assert_eq!(
            [25, 50, 75, 100].map(|i| natural_tier(24, i, 1.0)),
            [4, 3, 2, 2]
        );
        let mut tree = Tree::default();
        for i in 0..100 {
            let mut digest = layers();
            digest.meta.importance = 50;
            tree.push(i, i + 1, digest);
        }
        for budget in [0, 1, 80, 1000, 4000] {
            let result = tree.adaptive(budget, true, true, true);
            assert!(result.0.len() <= budget);
            assert_eq!(result, tree.adaptive(budget, true, true, true));
            if budget == 0 {
                assert!(tree.tiers.values().all(|&tier| tier == 5));
            }
        }
        assert!(!tree.adaptive(0, true, true, false).0.is_empty());
        assert!(tree.tiers.values().all(|&tier| tier == 4));
        assert_eq!(tree.references().lines().count(), 4);
    }

    #[test]
    fn adaptive_freeze_reload_and_state() {
        let mut tree = Tree::default();
        let mut digest = layers();
        let mut meta = serde_json::to_value(&digest.meta).unwrap();
        meta["constraints"] = serde_json::json!(["no push"]);
        digest.meta = serde_json::from_value(meta).unwrap();
        tree.push(0, 1, digest.clone());
        let prefix = tree.adaptive(500, true, true, true).0;
        assert!(!prefix.contains("no push"));
        let mut tree: Tree = serde_json::from_value(serde_json::to_value(tree).unwrap()).unwrap();
        tree.push(1, 2, digest);
        let (m0, m1) = tree.adaptive(200, false, true, true);
        assert_eq!(m0, prefix);
        assert!(m1.contains("n2") && !m1.contains("n1"));
        assert_eq!(tree.anchors(), "[n2] no push");
        assert!(tree.adaptive(0, true, true, true).0.is_empty());
    }

    #[test]
    fn adaptive_legacy_and_splice() {
        let mut tree = Tree::default();
        for i in 0..5 {
            tree.push(i * 2, i * 2 + 2, layers());
        }
        let mut legacy = serde_json::to_value(tree).unwrap();
        legacy["nodes"]["n6"] = serde_json::json!({
            "level": 2, "start": 0, "end": 10, "layers": layers().layers,
            "children": ["n1", "n2", "n3", "n4", "n5"]
        });
        legacy["roots"] = serde_json::json!(["n6"]);
        let mut tree: Tree = serde_json::from_value(legacy).unwrap();
        assert_eq!(tree.units(), ["n1", "n2", "n3", "n4", "n5"]);
        let mut missing = tree.clone();
        missing.nodes.remove("n3");
        assert_eq!(missing.units(), ["n6"]);
        tree.adaptive(500, true, true, true);
        let before = serde_json::to_value(&tree).unwrap();
        let mut replacement = Tree::default();
        replacement.push(2, 6, layers());
        assert!(!tree.truncate_from(3));
        assert!(!tree.splice(2, 8, replacement.clone()));
        assert_eq!(before, serde_json::to_value(&tree).unwrap());
        assert!(tree.splice(2, 6, replacement));
        assert!(tree.frozen.is_empty());
        assert_eq!(tree.units(), ["n1", "n7", "n4", "n5"]);
        assert!(tree.valid(10));
        assert!(tree.truncate_from(6));
        tree.push(6, 8, layers());
        assert!(tree.valid(8));
        assert_eq!(tree.units(), ["n1", "n7", "n8"]);
    }

    #[test]
    fn reads_nested_legacy_sources_without_metadata() {
        let tree: Tree = serde_json::from_value(serde_json::json!({
            "roots": ["n3"],
            "nodes": {
                "n3": {"level":3,"start":0,"end":2,"layers":layers().layers,"children":["n2"]},
                "n2": {"level":2,"start":0,"end":2,"layers":layers().layers,"children":["n1"]},
                "n1": {"level":1,"start":0,"end":2,"layers":layers().layers,"children":[]}
            }
        }))
        .unwrap();
        assert!(tree.valid(2));
        assert_eq!(tree.units(), ["n1"]);
        assert!(tree.references().contains("n1"));
    }
}
