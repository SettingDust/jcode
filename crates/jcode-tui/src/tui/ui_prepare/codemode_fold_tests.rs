use super::*;

#[test]
fn codemode_fold_preserves_output_and_repeated_calls() {
    let body = "console:\nhello\nresult:\n42\n\n[2 tool calls, 0.1s]";
    let data = serde_json::json!({"names": ["read", "read"], "total": 2});
    let output = format!("{body}\n[codemode calls] {data}");
    let (original, calls) = codemode_calls(&output).unwrap();
    assert_eq!(original, body);
    assert_eq!(calls.names, ["read", "read"]);
    assert_eq!(script_body(body), "console:\nhello\nresult:\n42");
    assert_ne!(child_key(1, "id", 0), child_key(1, "id", 1));
    assert_ne!(child_key(1, "id", 0), child_key(2, "id", 0));
    assert!(codemode_calls(body).is_none());
    assert!(codemode_calls("result:\n[codemode calls] invalid").is_none());
    assert!(codemode_calls(&format!("{output}\nmore text")).is_none());
}

#[test]
fn codemode_fold_only_removes_script_metadata() {
    assert_eq!(
        script_body("[codemode] result:\n42\n\n[1 tool call, 0.2s, stored: a]"),
        "42"
    );
    assert_eq!(script_body("result: undefined\n\n[1 tool call, 0.1s]"), "");
    assert_eq!(script_body("result:\n[42]"), "[42]");
    assert!(always_visible("functions.apply_patch"));
    assert!(always_visible("Edit"));
    assert!(always_visible("write"));
    assert!(!always_visible("read"));
}

#[test]
fn codemode_fold_hits_use_message_relative_rows_not_labels() {
    let mut acc = BodyAcc::default();
    acc.push_auto(Line::from("same"));
    acc.segments.push((1, 1, 1, 0));
    // Identical labels, including an inert sibling before the second child.
    acc.fold_rows.extend([(1, true, None), (2, false, None), (4, false, Some(1))]);
    for _ in 1..6 {
        acc.push_auto(Line::from("same"));
    }
    acc.segments.push((2, 6, 6, 0));
    let frame = PreparedChatFrame::from_single(Arc::new(acc.wrap(40)));
    assert_eq!(frame.fold_at_line(0), None);
    assert_eq!(frame.fold_at_line(1), Some((true, None)));
    assert_eq!(frame.fold_at_line(2), Some((false, None)));
    assert_eq!(frame.fold_at_line(3), None);
    assert_eq!(frame.fold_at_line(4), Some((false, Some(1))));
    assert_eq!(frame.fold_at_line(5), None);
}
