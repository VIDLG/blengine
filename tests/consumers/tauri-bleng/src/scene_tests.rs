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
}

#[test]
fn the_query_script_escapes_its_selector() {
    let script = query_script("phase");
    assert!(script.contains("document.querySelectorAll(\"[data-testid=\\\"phase\\\"]\")"));
    assert!(script.contains("count: els.length"));
    // A testid containing a quote cannot break out of the JS string: the quote is escaped,
    // so the literal `a"]` (which would close the string) never appears.
    let hostile = query_script("a\"]; alert(1); //");
    assert!(!hostile.contains("a\"]"));
    assert!(hostile.contains("a\\\""));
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
    assert!(script.contains("new Event('input', { bubbles: true })"));
    assert!(script.contains("\"world\""));
    assert!(script.contains("\"[data-testid=\\\"characteristic-write\\\"]\""));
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
