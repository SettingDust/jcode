pub(super) fn report(summary: &str) -> String {
    let [mut m0, mut m1, mut w0] = [0usize; 3];
    let [mut l1, mut l2, mut l3] = [0usize; 3];
    let mut found = false;
    let mut section = "";
    for line in summary.lines() {
        if matches!(line, "[M0]" | "[M1]" | "[W0]") {
            section = line;
            found = true;
            continue;
        }
        match section {
            "[M0]" => m0 += line.chars().count(),
            "[M1]" => m1 += line.chars().count(),
            "[W0]" => w0 += line.chars().count(),
            _ => {}
        }
        let Some((tag, body)) = line
            .trim_start()
            .strip_prefix('[')
            .and_then(|s| s.split_once(']'))
        else {
            continue;
        };
        match tag {
            "M0" => m0 += body.trim().chars().count(),
            "M1" => m1 += body.trim().chars().count(),
            "W0" => w0 += body.trim().chars().count(),
            _ => match tag.split_whitespace().next() {
                Some("L1") => l1 += 1,
                Some("L2") => l2 += 1,
                Some("L3") => l3 += 1,
                _ => continue,
            },
        }
        found = true;
    }
    if !found {
        return String::new();
    }
    format!(
        "\n- layer chars: M0 {m0}, M1 {m1}, W0 {w0}\n- summary nodes: L1 {l1}, L2 {l2}, L3 {l3}"
    )
}

#[cfg(test)]
mod tests {
    use super::report;

    #[test]
    fn counts_unicode_payloads_and_nodes_per_line() {
        let summary = "[M0] 中文\r\n[M0] x\n[M1] ab\n[W0] z\n[L1 a] x\n[L1 b]\n[L2 c]\n[L3 d]";
        assert_eq!(
            report(summary),
            "\n- layer chars: M0 3, M1 2, W0 1\n- summary nodes: L1 2, L2 1, L3 1"
        );
    }

    #[test]
    fn leaves_legacy_and_malformed_summaries_alone() {
        assert!(report("legacy [M0] text\n[L10 a]\n[M10] x\n[L1 incomplete").is_empty());
    }
}
