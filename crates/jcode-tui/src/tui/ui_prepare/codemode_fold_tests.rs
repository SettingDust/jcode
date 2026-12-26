use super::*;

#[test]
fn codemode_fold_preserves_output_and_repeated_calls() {
    let body = "console:\nhello\nresult:\n42\n\n[2 tool calls, 0.1s]";
    let data = serde_json::json!({"names": ["read", "read"], "total": 2});
    let output = format!("{body}\n[codemode calls] {data}");
    let (original, calls) = codemode_calls(&output).unwrap();
    assert_eq!(original, body);
    let icon = icon("read");
    assert_eq!(
        calls.rows().collect::<Vec<_>>(),
        [format!("    ├─ {icon} read"), format!("    └─ {icon} read")]
    );
    assert!(codemode_calls(body).is_none());
    assert!(codemode_calls("result:\n[codemode calls] invalid").is_none());
    assert!(codemode_calls(&format!("{output}\nmore text")).is_none());
}

#[test]
fn codemode_fold_reports_omitted_calls() {
    let calls = Calls { names: vec!["bash".into(); 32], total: 42 };
    assert_eq!(calls.rows().last().unwrap(), "    └─ +10 more");
}
