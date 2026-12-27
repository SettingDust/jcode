#[derive(serde::Deserialize)]
struct Index {
    version: u8,
    tree: Tree,
    #[serde(default)]
    reduced: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Tree {
    #[serde(default)]
    tiers: std::collections::HashMap<String, u8>,
}

fn tier_report(json: &str) -> Option<String> {
    let index = serde_json::from_str::<Index>(json).ok()?;
    if index.version != 2 {
        return None;
    }
    let mut counts = [0usize; 5];
    for tier in index.tree.tiers.into_values() {
        if (1..=5).contains(&tier) {
            counts[usize::from(tier - 1)] += 1;
        }
    }
    let [p1, p2, p3, p4, p5] = counts;
    Some(format!(
        "\n- history tiers: P1 {p1}, P2 {p2}, P3 {p3}, P4 {p4}, P5 {p5}\n- reduced tool results: {}",
        index.reduced.len()
    ))
}

pub(super) fn report(summary: &str, hierarchy: Option<&str>) -> String {
    let mut layers = [String::new(), String::new(), String::new()];
    let [mut l1, mut l2, mut l3] = [0usize; 3];
    let mut section = None;
    let mut found = false;
    for line in summary.lines() {
        let tagged = line
            .trim_start()
            .strip_prefix('[')
            .and_then(|s| s.split_once(']'));
        let mut payload = line;
        let mut target = section;
        if let Some((tag, body)) = tagged {
            if let Some(i) = ["M0", "M1", "W0"].iter().position(|&name| name == tag) {
                found = true;
                if body.is_empty() {
                    section = Some(i);
                    continue;
                }
                // Legacy inline tags apply only to the current line.
                target = Some(i);
                payload = body.trim();
            }
            match tag.split_whitespace().next() {
                Some("L1") => l1 += 1,
                Some("L2") => l2 += 1,
                Some("L3") => l3 += 1,
                _ => {}
            }
        }
        if let Some(i) = target {
            layers[i].push_str(payload);
            layers[i].push('\n');
        }
    }
    let mut output = String::new();
    if found || l1 + l2 + l3 > 0 {
        let [m0, m1, w0] = layers
            .each_ref()
            .map(|s| s.lines().map(|l| l.chars().count()).sum::<usize>());
        let [t0, t1, tw] = layers
            .each_ref()
            .map(|s| crate::util::estimate_tokens(s.strip_suffix('\n').unwrap_or(s)));
        output = format!(
            "\n- layer chars: M0 {m0}, M1 {m1}, W0 {w0}\n- summary nodes: L1 {l1}, L2 {l2}, L3 {l3}\n- estimated layer tokens: M0 {t0}, M1 {t1}, W0 {tw}"
        );
    }
    if let Some(stats) = hierarchy.and_then(tier_report) {
        output.push_str(&stats);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::report;

    #[test]
    fn counts_unicode_payloads_and_nodes_per_line() {
        let summary = "[M0] 中文\r\n[M0] x\n[M1] ab\n[W0] z\n[L1 a] x\n[L1 b]\n[L2 c]\n[L3 d]";
        assert!(
            report(summary, None).starts_with(
                "\n- layer chars: M0 3, M1 2, W0 1\n- summary nodes: L1 2, L2 1, L3 1"
            )
        );
    }

    #[test]
    fn leaves_legacy_and_malformed_summaries_alone() {
        assert!(report("legacy [M0] text\n[L10 a]\n[M10] x\n[L1 incomplete", None).is_empty());
        for old in ["{", r#"{"version":1,"tree":{}}"#] {
            assert_eq!(report("[M0]\nx", Some(old)), report("[M0]\nx", None));
        }
    }

    #[test]
    fn reports_v3_tiers_reductions_and_layer_usage() {
        let json =
            r#"{"version":2,"tree":{"tiers":{"a":1,"b":5,"c":5,"d":0,"e":6}},"reduced":["x","y"]}"#;
        let out = report("[M0]\n中文\nx\n[M1]\nabc\n[W0]\nwork", Some(json));
        assert!(out.contains("M0 3, M1 3, W0 4"));
        assert!(out.contains(&format!(
            "estimated layer tokens: M0 {}, M1 {}, W0 {}",
            crate::util::estimate_tokens("中文\nx"),
            crate::util::estimate_tokens("abc"),
            crate::util::estimate_tokens("work")
        )));
        assert!(out.contains("P1 1, P2 0, P3 0, P4 0, P5 2"));
        assert!(out.contains("reduced tool results: 2"));
    }
}
