//! Unit tests for the scene driver's plan model and DOM queries.
//!
//! Everything here is pure: scripts are built as strings and results are parsed from the
//! text `wry` would hand back, so no window is needed. The live execution is
//! `just tauri::scene`, which runs a real window against the fake backend.

use super::*;

const WELL_FORMED: &str = r#"
{
  "scene": "scan",
  "step_timeout_ms": 5000,
  "steps": [
    {"op": "wait", "id": "phase", "equals": "connected", "timeout_ms": 30000},
    {"op": "tap", "text": "Scan 5s"},
    {"op": "wait", "id": "advertisement", "count": 1, "timeout_ms": 10000},
    {"op": "read", "id": "adapter-name", "as": "adapter"},
    {"op": "sleep", "ms": 10}
  ]
}
"#;

#[test]
fn a_well_formed_plan_parses() {
    let plan = parse_plan(WELL_FORMED).expect("the plan is valid");
    assert_eq!(plan.scene, "scan");
    assert_eq!(plan.step_timeout_ms, 5000);
    assert_eq!(plan.steps.len(), 5);
    assert_eq!(plan.steps[1].name(), "tap");
}

#[test]
fn the_step_timeout_defaults_when_omitted() {
    let plan = parse_plan(r#"{"scene": "empty", "steps": []}"#).expect("valid");
    assert_eq!(plan.step_timeout_ms, DEFAULT_STEP_TIMEOUT_MS);
    assert!(plan.steps.is_empty());
}

#[test]
fn a_wait_without_a_target_is_rejected() {
    let detail = parse_plan(r#"{"scene": "x", "steps": [{"op": "wait", "equals": "a"}]}"#)
        .expect_err("no id");
    assert!(detail.contains("`wait` needs an `id`"), "{detail}");
}

#[test]
fn a_tap_without_a_target_is_rejected() {
    let detail = parse_plan(r#"{"scene": "x", "steps": [{"op": "tap"}]}"#).expect_err("no target");
    assert!(
        detail.contains("`tap` needs an `id` or a `text`"),
        "{detail}"
    );
}

#[test]
fn an_unknown_step_is_rejected() {
    assert!(parse_plan(r#"{"scene": "x", "steps": [{"op": "swipe"}]}"#).is_err());
}

#[test]
fn surface_matches_equals_contains_and_count() {
    let surface = json!({"found": true, "count": 2, "text": "connected"});
    assert!(surface_matches(
        &surface,
        Some("connected"),
        None,
        None,
        None
    ));
    assert!(surface_matches(&surface, None, Some("connect"), None, None));
    assert!(surface_matches(&surface, None, None, Some(2), None));
    assert!(surface_matches(&surface, None, None, None, Some(1)));
    assert!(!surface_matches(
        &surface,
        Some("connecting"),
        None,
        None,
        None
    ));
    assert!(!surface_matches(&surface, None, Some("apple"), None, None));
    assert!(!surface_matches(&surface, None, None, Some(1), None));
    assert!(!surface_matches(&surface, None, None, None, Some(3)));

    let missing = json!({"found": false, "count": 0, "text": ""});
    assert!(!surface_matches(&missing, None, None, None, None));
    // Asking for zero matches is legal and must not require `found`.
    assert!(surface_matches(&missing, None, None, Some(0), None));
    // "at least one" is false on an empty surface.
    assert!(!surface_matches(&missing, None, None, None, Some(1)));
}

#[test]
fn a_quoted_string_result_is_unwrapped() {
    // `wry` serializes the script's value; a string arrives JSON-quoted.
    assert_eq!(
        parse_result("\"{\\\"found\\\":true}\"").expect("unwraps"),
        json!({"found": true})
    );
    assert_eq!(
        parse_result("{\"found\":true}").expect("plain object"),
        json!({"found": true})
    );
    assert!(parse_result("not json").is_err());
    let eval_err = parse_result("{\"__bleng_eval_error\":\"SyntaxError: bad selector\"}")
        .expect_err("eval exception must fail fast");
    assert!(eval_err.contains("SyntaxError: bad selector"), "{eval_err}");
}

#[test]
fn the_query_script_escapes_its_selector() {
    let script = query_script("phase");
    assert!(script.contains("document.querySelectorAll(\"[data-testid=\\\"phase\\\"]\")"));
    assert!(script.contains("count: els.length"));
    // A testid containing a quote or backslash is escaped for CSS attribute syntax AND JS string
    // literal syntax, so it cannot break out of either layer.
    let hostile = query_script("a\"]; alert(1); //");
    assert!(!hostile.contains("a\"]"));
    assert!(hostile.contains("a\\\\\\\""));
}

#[test]
fn the_tap_script_targets_buttons_and_reports_why_it_failed() {
    let script = tap_script(None, Some("Scan 5s"), None, None);
    assert!(script.contains("scope.querySelectorAll(\"button\")"));
    assert!(script.contains("label(el) === wanted"));
    assert!(script.contains("reason: 'disabled'"));
    assert!(script.contains("reason: 'not-found'"));

    let scoped = tap_script(None, Some("Connect"), Some("advertisement"), None);
    assert!(scoped.contains("document.querySelectorAll(\"[data-testid=\\\"advertisement\\\"]\")"));

    let by_id = tap_script(Some("[data-testid=\"phase\"]"), None, None, None);
    assert!(by_id.contains("querySelectorAll(\"[data-testid=\\\"phase\\\"]\")"));
    assert!(by_id.contains("wanted === ''"));
}

#[test]
fn a_scoped_tap_can_pick_the_node_by_text() {
    let script = tap_script(None, Some("Read"), Some("characteristic"), Some("fff1"));
    assert!(script.contains("scopes.find((node) => (node.textContent || '').includes("));
    assert!(script.contains("\"fff1\""));
}

#[test]
fn the_type_script_uses_the_react_compatible_setter() {
    let script = type_script("characteristic-write", "world", None, None);
    assert!(script.contains("HTMLInputElement.prototype"));
    assert!(script.contains("reason: 'not-input'"));
    assert!(script.contains("new Event('input', { bubbles: true })"));
    assert!(script.contains("\"world\""));
    assert!(script.contains("\"[data-testid=\\\"characteristic-write\\\"]\""));
}

#[test]
fn read_step_defaults_label_when_as_omitted() {
    let plan = parse_plan(r#"{"scene": "x", "steps": [{"op": "read", "id": "adapter-name"}]}"#)
        .expect("read without `as` should parse");
    match &plan.steps[0] {
        Step::Read { id, label, .. } => {
            assert_eq!(id, "adapter-name");
            assert_eq!(label.as_deref(), None);
        }
        other => panic!("expected Step::Read, got {other:?}"),
    }
}

#[test]
fn a_scoped_type_can_pick_the_row_by_text() {
    let script = type_script(
        "characteristic-write",
        "cli",
        Some("characteristic"),
        Some("fff10000"),
    );
    assert!(script.contains("document.querySelectorAll(\"[data-testid=\\\"characteristic\\\"]\")"));
    assert!(script.contains("\"fff10000\""));
    assert!(script.contains("scope.querySelector(\"[data-testid=\\\"characteristic-write\\\"]\")"));
    assert!(!script.contains("const el = document.querySelector"));
}

#[test]
fn a_read_can_pick_the_first_matching_node() {
    let surface = json!({
        "found": true,
        "count": 2,
        "texts": ["char fff1 \"hello\"", "char fff2 \"world\""],
        "text": "char fff1 \"hello\"\nchar fff2 \"world\""
    });
    assert_eq!(
        first_node_containing(&surface, "world").as_deref(),
        Some("char fff2 \"world\"")
    );
    assert_eq!(first_node_containing(&surface, "absent"), None);
}

#[test]
fn descriptions_name_the_expectation() {
    assert_eq!(
        describe_expectation(Some("a"), None, None, None),
        "text == \"a\""
    );
    assert_eq!(
        describe_expectation(None, Some("b"), Some(1), None),
        "text contains \"b\" and count == 1"
    );
    assert_eq!(
        describe_expectation(None, None, None, Some(1)),
        "count >= 1"
    );
    assert_eq!(
        describe_expectation(None, None, None, None),
        "the element to exist"
    );
    assert_eq!(
        describe_tap(None, Some("Scan"), Some("host")),
        "a control labelled \"Scan\" inside `host`"
    );
}

#[test]
fn harness_mode_parses_full_22_scene_step_vocabulary() {
    let plan = parse_plan(
        r#"{
            "scene": "notification",
            "mode": "harness",
            "steps": [
                {"op": "activate"},
                {"op": "answerAlert", "rules": [{"match": ["Bluetooth"], "buttons": ["Allow"]}], "grace": 0.5},
                {"op": "wait", "id": "formal-host-title", "exists": true},
                {"op": "tap", "id": "start-session"},
                {"op": "wait", "id": "run-status", "status": {"state": "started"}, "timeout": 90},
                {"op": "setText", "id": "scan-service-filter", "text": "12345678-1234-5678-1234-56789abcdef0", "timeout": 30},
                {"op": "tapUntil", "id": "next-scan-event", "until": {"id": "scan-latest", "labelContains": "name="}, "maxTaps": 40, "advance": "gattReadTotal", "timeout": 180},
                {"op": "tapWhen", "id": "gatt-subscribe", "when": {"id": "gatt-subscribe", "enabled": true}, "timeout": 20},
                {"op": "waitAny", "any": [{"id": "run-status", "status": {"notify": "subscribed"}}, {"id": "run-status", "status": {"notify": "failed"}}], "timeout": 30},
                {"op": "still", "id": "run-status", "status": {"link": "connected"}, "for": 2.0},
                {"op": "handoff", "action": "publish"},
                {"op": "background", "for": 3.0},
                {"op": "read", "id": "action-ledger", "as": "ledger"}
            ]
        }"#,
    )
    .expect("full RN-aligned 18-scene plan must parse cleanly");
    assert_eq!(plan.mode, SurfaceMode::Harness);
    assert_eq!(plan.steps.len(), 13);
    assert_eq!(plan.steps[6].name(), "tapUntil");
    assert_eq!(plan.steps[10].name(), "handoff");
    assert_eq!(plan.steps[11].name(), "background");
}

#[test]
fn condition_matches_status_enabled_exists_and_value() {
    let status_surface = json!({
        "found": true,
        "count": 1,
        "text": "state=started;page=Current run;link=connected;gattReadTotal=2",
        "enabled": true,
        "value": null
    });
    let mut expected = BTreeMap::new();
    expected.insert("state".to_owned(), "started".to_owned());
    expected.insert("link".to_owned(), "connected".to_owned());
    expected.insert("gattReadTotal".to_owned(), "2".to_owned());
    assert!(condition_matches(
        &status_surface,
        &Condition {
            id: "run-status".to_owned(),
            status: Some(expected.clone()),
            ..Condition::default()
        }
    ));
    expected.insert("link".to_owned(), "disconnected".to_owned());
    assert!(!condition_matches(
        &status_surface,
        &Condition {
            id: "run-status".to_owned(),
            status: Some(expected),
            ..Condition::default()
        }
    ));

    let missing = json!({"found": false, "count": 0, "text": "", "enabled": false, "value": null});
    assert!(condition_matches(
        &missing,
        &Condition {
            id: "gone".to_owned(),
            exists: Some(false),
            ..Condition::default()
        }
    ));
    assert!(!condition_matches(
        &missing,
        &Condition {
            id: "gone".to_owned(),
            enabled: Some(true),
            ..Condition::default()
        }
    ));

    let input_surface = json!({
        "found": true,
        "count": 1,
        "text": "",
        "enabled": true,
        "value": "01"
    });
    assert!(condition_matches(
        &input_surface,
        &Condition {
            id: "gatt-write-value".to_owned(),
            value: Some("01".to_owned()),
            enabled: Some(true),
            ..Condition::default()
        }
    ));
}

#[test]
fn tap_until_observation_matches_scene_native_advertisement_contract() {
    let surface = json!({
        "found": true,
        "count": 1,
        "text": "name=\"BlengFixture\"; rssi=-48; connectable=true\nservice data=service=1234: 2 bytes [aa bb]"
    });
    let observed = format_tap_until_observed("scan-latest", 2, &surface);
    assert_eq!(observed["taps"], json!(2));
    assert!(
        observed["scan-latest"]
            .as_str()
            .unwrap_or_default()
            .starts_with("exists label=name=\"BlengFixture\"")
    );
}

#[test]
fn type_script_refuses_disabled_input() {
    let script = type_script("scan-service-filter", "uuid", None, None);
    assert!(script.contains("if (el.disabled) return { typed: false, reason: 'disabled' }"));
}

#[test]
fn parse_plan_rejects_unsafe_run_id_empty_scene_and_zero_max_taps() {
    for bad_run_id in ["", "../escape", "dir/file", "..", "a\\b", "bad run"] {
        let json = serde_json::json!({"scene": "x", "run_id": bad_run_id, "steps": []}).to_string();
        assert!(
            parse_plan(&json).is_err(),
            "run_id {bad_run_id:?} must be rejected"
        );
    }
    assert!(parse_plan(r#"{"scene": "  ", "steps": []}"#).is_err());
    assert!(
        parse_plan(
            r#"{"scene": "x", "steps": [{"op": "tapUntil", "id": "btn", "until": {"id": "out"}, "maxTaps": 0}]}"#
        )
        .is_err()
    );
}

#[test]
fn condition_matches_checks_both_equals_and_label_fields() {
    let surface =
        json!({"found": true, "count": 1, "text": "exact-value", "enabled": true, "value": null});
    assert!(condition_matches(
        &surface,
        &Condition {
            id: "x".to_owned(),
            equals: Some("exact-value".to_owned()),
            label: Some("exact-value".to_owned()),
            contains: Some("exact".to_owned()),
            label_contains: Some("value".to_owned()),
            ..Condition::default()
        }
    ));
    assert!(!condition_matches(
        &surface,
        &Condition {
            id: "x".to_owned(),
            equals: Some("exact-value".to_owned()),
            label: Some("other".to_owned()),
            ..Condition::default()
        }
    ));
    assert!(!condition_matches(
        &surface,
        &Condition {
            id: "x".to_owned(),
            contains: Some("exact".to_owned()),
            label_contains: Some("missing".to_owned()),
            ..Condition::default()
        }
    ));
}

#[test]
fn resolve_container_handoff_dir_ignores_bare_receipt_paths_and_uses_parent_otherwise() {
    if std::env::var_os(HANDOFF_ENV).is_none_or(|v| v.is_empty()) {
        assert_eq!(
            resolve_container_handoff_dir(Path::new("receipt.json")),
            None
        );
        assert_eq!(
            resolve_container_handoff_dir(Path::new("/tmp/scene-run/receipt.json")),
            Some(PathBuf::from("/tmp/scene-run/handoff"))
        );
    }
}
