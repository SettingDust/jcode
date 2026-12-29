pub(super) fn local_kind(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase().replace("已经", "已");
    if text.contains(['?', '？']) {
        return None;
    }
    // Only qualify the evidence itself. A later plan can share the same passage.
    let asserted = |before: &str| {
        !concat!(
            "如果|预计|可能|也许|应该|大概|猜测|似乎|希望|是否|能否|等到|轮询|还没|不一定|",
            "我先|将|正在等|还在等|我会|计划|准备|打算|接下来|尚未|没有|未能|看看|",
            "if |might |may |should |probably |whether |will |'ll |waiting for |not |expect |plan to "
        ).split('|').any(|word| before.contains(word))
    };
    let evidence = |marker: &str| {
        text.split_once(marker).is_some_and(|(before, _)| {
            (!marker.is_ascii() || !before.ends_with(|c: char| c.is_ascii_alphabetic()))
                && asserted(before)
        })
    };
    for (kind, markers) in [
        (
            "verification",
            &[
                "项失败",
                "已验证",
                "已复现",
                "也能复现",
                "可以复现",
                "tests passed",
                "tests failed",
                "test passed",
                "test failed",
                "verified that ",
                "i reproduced ",
            ][..],
        ),
        (
            "decision",
            &[
                "已决定",
                "已改用",
                "决定采用",
                "we decided to ",
                "i decided to ",
            ][..],
        ),
        (
            "discovery",
            &[
                "另外发现",
                "已确认",
                "已定位",
                "查明了",
                "我发现",
                "发现了",
                "里发现",
                "中发现",
                "暴露了",
                "i found that ",
                "we found that ",
            ][..],
        ),
        (
            "progress",
            &[
                "已修复",
                "已完成",
                "已提交",
                "已接入",
                "已实现",
                "已更新",
                "我更新了",
                "已合并",
                "fixed ",
                "implemented ",
            ][..],
        ),
    ] {
        if markers.iter().any(|marker| evidence(marker)) {
            return Some(kind);
        }
    }
    for subject in ["回归", "测试", "复测", "验证", "构建", "检查"] {
        let Some((before, tail)) = text.split_once(subject) else {
            continue;
        };
        if !asserted(before) || before.contains("等待") || before.trim_end().ends_with('等') {
            continue;
        }
        let tail = tail.trim_start_matches([' ', '已', '均', '都']);
        let tail = tail.strip_prefix("全部").unwrap_or(tail);
        if ["通过", "失败", "超时"].iter().any(|s| tail.starts_with(s))
            || (tail.starts_with('在') && tail.split(['。', '，', ',']).next()?.contains("时超时"))
        {
            return Some("verification");
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::local_kind;
    #[test]
    fn reports_outcomes_with_context() {
        for (text, kind) in [
            (
                "首轮 45 项测试全部通过，包括重复回放。接下来我会检查日志。",
                "verification",
            ),
            (
                "我发现原生压缩有一条独立路径，之前会漏掉补录，已让它复用同一个完成回调。",
                "discovery",
            ),
            (
                "常规压缩有一项测试在等待完成事件时超时，单独运行也能复现。",
                "verification",
            ),
            ("轮末和压缩回调已经接入。", "progress"),
            (
                "TUI 首轮有 1 项失败。测试绕过了正式刷新入口。",
                "verification",
            ),
            ("截图也暴露了两个问题：展开后重复显示首句。", "discovery"),
            (
                "最后一轮回放通过了 10 个状态检查，但我在画面里发现部分时间只显示到分钟。",
                "discovery",
            ),
            ("Herdr 新增的首句去重回归已通过。", "verification"),
            (
                "On retry, 12 tests passed. I'll check formatting next.",
                "verification",
            ),
            ("After review, we decided to reuse the parser.", "decision"),
        ] {
            assert_eq!(local_kind(text), Some(kind), "{text}");
        }
    }
    #[test]
    fn skips_non_results() {
        for text in [
            "等测试通过后再提交。",
            "还在等待构建完成。",
            "我会检查回调是否已接入。",
            "这可能是测试失败的原因。",
            "I'll check whether the tests passed.",
            "The bug might be fixed now.",
        ] {
            assert_eq!(local_kind(text), None, "{text}");
        }
    }
}
