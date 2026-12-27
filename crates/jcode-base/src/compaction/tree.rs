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
    #[serde(default)]
    meta: tiers::Metadata,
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

    pub(super) fn latest_gist(&self) -> Option<&str> {
        self.roots
            .last()
            .and_then(|id| self.nodes.get(id))
            .map(|n| n.layers[3].as_str())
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

    fn merge(&mut self, at: usize, digest: tiers::Digest) {
        let children: Vec<_> = self.roots.drain(at..at + WIDTH).collect();
        let first = &self.nodes[&children[0]];
        let id = self.insert(Node {
            level: first.level + 1,
            start: first.start,
            end: self.nodes[&children[WIDTH - 1]].end,
            layers: digest.layers,
            meta: digest.meta,
            children,
        });
        self.roots.insert(at, id);
    }

    pub(super) async fn fold(&mut self, provider: Arc<dyn Provider>, budget: usize) -> Result<()> {
        while let Some(at) = self.group() {
            let mut children = Vec::with_capacity(WIDTH);
            for id in &self.roots[at..at + WIDTH] {
                let node = &self.nodes[id];
                // Use P1 whenever possible. Never merge from a gist alone.
                let summary = if node.layers[0].chars().count() <= budget / WIDTH {
                    &node.layers[0]
                } else {
                    &node.layers[1]
                };
                children.push(serde_json::json!({"id":id,"level":node.level,"range":[node.start,node.end],"summary":summary,"metadata":node.meta}));
            }
            let layers = tiers::merge(provider.clone(), &children).await?;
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
        // Ranking affects detail only. Emission order remains chronological.
        let mut seen = std::collections::HashSet::new();
        let mut rows: Vec<_> = ids
            .iter()
            .map(|id| {
                let node = &self.nodes[id];
                let mut header = node.header(id);
                for anchor in node.meta.anchors() {
                    if seen.insert(anchor) {
                        header.push_str("\n- ");
                        header.push_str(anchor);
                    }
                }
                (header, node, node.layers[3].as_str())
            })
            .collect();
        let minimum = rows
            .iter()
            .map(|(header, _, text)| header.chars().count() + 1 + text.chars().count())
            .sum::<usize>()
            + rows.len().saturating_sub(1);
        let mut spare = budget.saturating_sub(minimum);
        let mut priority: Vec<_> = (0..rows.len()).collect();
        priority.sort_unstable_by_key(|&i| std::cmp::Reverse((rows[i].1.meta.importance / 20, i)));
        for i in priority {
            let (_, node, text) = &mut rows[i];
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

    fn layers() -> tiers::Digest {
        tiers::Digest {
            meta: Default::default(),
            layers: ["约束证据详情", "约束证据", "约束证", "约束"].map(String::from),
        }
    }

    #[test]
    fn importance_changes_detail_without_reordering_or_forgetting_constraints() {
        let mut tree = Tree::default();
        let mut first = layers();
        first.meta=serde_json::from_value(serde_json::json!({"importance":95,"facts":[],"constraints":["no push"],"events":[],"openTasks":[],"userObservations":[],"decisions":[]})).unwrap();
        tree.push(0, 1, first);
        tree.push(1, 2, layers());
        let min = tree.project(&tree.roots, 0);
        let text = tree.project(&tree.roots, min.chars().count() + 4);
        assert!(text.contains("no push"));
        assert!(text.find("详情").unwrap() < text.find("n2").unwrap());
        assert!(text.ends_with("约束"));
        let mut old = serde_json::to_value(tree).unwrap();
        old["nodes"]["n1"].as_object_mut().unwrap().remove("meta");
        assert!(serde_json::from_value::<Tree>(old).unwrap().valid(2));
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
