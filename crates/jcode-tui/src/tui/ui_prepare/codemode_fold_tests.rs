use super::*;

#[test]
fn codemode_fold_preserves_output_and_repeated_calls() {
    let body = "console:\nhello\nresult:\n42\n\n[2 tool calls, 0.1s]";
    let data = serde_json::json!({"names": ["read", "read"], "total": 2});
    let output = format!("{body}\n[codemode calls] {data}");
    let (original, calls) = codemode_calls(&output).unwrap();
    assert_eq!(original, body);
    let rows = calls.rows(|i| i == 1);
    assert_eq!(rows.len(), 3);
    assert_eq!(child_header(&rows[0]), Some(0));
    assert_eq!(child_header(&rows[1]), Some(1));
    assert_eq!(child_header(&rows[2]), None);
    assert!(rows[0].contains(FOLD_CLOSED));
    assert!(rows[1].contains(FOLD_OPEN));
    assert!(rows[2].contains("timing unavailable"));
    assert_ne!(child_key(1, "id", 0), child_key(1, "id", 1));
    assert_ne!(child_key(1, "id", 0), child_key(2, "id", 0));
    assert!(codemode_calls(body).is_none());
    assert!(codemode_calls("result:\n[codemode calls] invalid").is_none());
    assert!(codemode_calls(&format!("{output}\nmore text")).is_none());
}

#[test]
fn codemode_fold_reports_omitted_calls() {
    let calls = Calls {
        names: vec!["bash".into(); 32],
        total: 42,
        previews: vec![],
        activity: vec![Some(("error".into(), 17))],
    };
    let rows = calls.rows(|i| i == 0);
    assert!(rows[1].contains("error · 17 ms"));
    assert_eq!(rows.last().unwrap(), "    +10 more");
}
