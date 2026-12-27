use super::*;
use std::collections::BTreeMap;

const WIDTH: usize = 5;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Tree {
    nodes: BTreeMap<String, Node>,
    roots: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Node {
    level: u8,
    start: usize,
    end: usize,
    layers: [String; 4],
    children: Vec<String>,
}

impl Tree {
    pub(super) fn len(&self) -> usize {
        self.nodes.len()
    }

    fn insert(&mut self, node: Node) -> String {
        let id = format!("n{}", self.len() + 1);
        self.nodes.insert(id.clone(), node);
        id
    }

    pub(super) fn push(&mut self, start: usize, end: usize, layers: [String; 4]) {
        let id = self.insert(Node {
            level: 1,
            start,
            end,
            layers,
            children: vec![],
        });
        self.roots.push(id);
    }

    pub(super) fn needs_merge(&self) -> bool {
        self.group().is_some()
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
    fn group(&self) -> Option<usize> {
        self.roots.windows(WIDTH).position(|ids| {
            let level = self.nodes[&ids[0]].level;
            level < 3 && ids.iter().all(|id| self.nodes[id].level == level)
        })
    }

    fn merge(&mut self, at: usize, layers: [String; 4]) {
        let children: Vec<_> = self.roots.drain(at..at + WIDTH).collect();
        let first = &self.nodes[&children[0]];
        let id = self.insert(Node {
            level: first.level + 1,
            start: first.start,
            end: self.nodes[&children[WIDTH - 1]].end,
            layers,
            children,
        });
        self.roots.insert(at, id);
    }

    pub(super) async fn fold(&mut self, provider: Arc<dyn Provider>, budget: usize) -> Result<()> {
        while let Some(at) = self.group() {
            let messages: Vec<_> = self.roots[at..at + WIDTH]
                .iter()
                .map(|id| {
                    let node = &self.nodes[id];
                    // Keep at least P4 intact for every child, even for tiny projection budgets.
                    let text = node
                        .layers
                        .iter()
                        .find(|s| s.chars().count() <= budget / WIDTH)
                        .unwrap_or(&node.layers[3]);
                    Message::user(&format!("{}\n{text}", node.header(id)))
                })
                .collect();
            let layers = tiers::summarize(provider.clone(), &messages).await?;
            self.merge(at, layers);
        }
        Ok(())
    }

    pub(super) fn render(&self, budget: usize) -> (String, String) {
        // Freeze the allocation independently of new leaves so appends preserve the prefix.
        let split = self.roots.partition_point(|id| self.nodes[id].level > 1);
        let frozen = self.project(&self.roots[..split], budget / 2);
        let remaining =
            budget.saturating_sub(frozen.chars().count() + usize::from(!frozen.is_empty()));
        (frozen, self.project(&self.roots[split..], remaining))
    }

    fn project(&self, ids: &[String], budget: usize) -> String {
        // Reserve minimum coverage first, then spend spare characters newest first.
        let mut rows: Vec<_> = ids
            .iter()
            .map(|id| {
                let node = &self.nodes[id];
                (node.header(id), node, node.layers[3].as_str())
            })
            .collect();
        let minimum = rows
            .iter()
            .map(|(header, _, text)| header.chars().count() + 1 + text.chars().count())
            .sum::<usize>()
            + rows.len().saturating_sub(1);
        let mut spare = budget.saturating_sub(minimum);
        for (_, node, text) in rows.iter_mut().rev() {
            let available = spare.saturating_add(text.chars().count());
            if let Some(layer) = node.layers.iter().find(|s| s.chars().count() <= available) {
                *text = layer;
                spare = available - layer.chars().count();
            }
        }
        let output = rows
            .into_iter()
            .map(|(header, _, text)| format!("{header}\n{text}"))
            .collect::<Vec<_>>()
            .join("\n");
        // The budget is soft: never lose the only reference to a source range.
        output
    }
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

    fn layers() -> [String; 4] {
        ["约束证据详情", "约束证据", "约束证", "约束"].map(String::from)
    }

    #[test]
    fn retains_sources_through_level_three() {
        let mut tree = Tree::default();
        for i in 0..125 {
            tree.push(i, i + 1, layers());
            while let Some(at) = tree.group() {
                tree.merge(at, layers());
            }
        }
        let json = serde_json::to_value(&tree).unwrap();
        assert_eq!(json["nodes"]["n1"]["start"], 0);
        let tree: Tree = serde_json::from_value(json).unwrap();
        assert_eq!(tree.len(), 155);
        assert_eq!(tree.roots.len(), 5);
        let root = &tree.nodes[&tree.roots[0]];
        assert_eq!((root.level, root.start, root.end), (3, 0, 25));
        assert_eq!(tree.nodes[&root.children[0]].children[0], "n1");
    }

    #[test]
    fn frozen_prefix_and_unicode_budget() {
        let mut tree = Tree::default();
        for i in 0..5 {
            tree.push(i, i + 1, layers());
        }
        tree.merge(0, layers());
        let prefix = tree.render(500).0;
        assert!(prefix.contains("详情"));
        tree.push(5, 6, layers());
        let (frozen, delta) = tree.render(500);
        assert_eq!(prefix, frozen);
        assert!(delta.contains("n7"));
        let tight = delta.chars().count() - 2;
        assert!(tree.project(&tree.roots[1..], tight).ends_with("约束证据"));
        for budget in 0..200 {
            let (a, b) = tree.render(budget);
            assert!(a.contains("n6") && b.contains("n7"));
        }
    }
}
