//! The wire's cross-language contract: one set of JSON bytes, parsed here and in TypeScript.
//!
//! Round-tripping our own serde types proves the Rust side is self-consistent; it cannot prove
//! that the other language in the room reads the same bytes. These fixtures are the shared
//! witness: `fixtures/{request,frame}/*.json` are parsed here and again by
//! `frontends/dashboard/src/fixtures.test.ts`, which feeds every frame through the real reducer.
//!
//! A fixture is also where the wire invariants take concrete form: ids are decimal **strings**,
//! byte payloads are canonical base64, and a number is a number — never a `u64` that JavaScript
//! would round.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bleng_wire::{ClientRequest, ServerFrame, base64_decode, parse_request};
use serde_json::Value;

/// Fields the wire spells as decimal strings, because a `u64` does not survive JSON in JS.
const ID_FIELDS: &[&str] = &[
    "peripheral",
    "connection",
    "session",
    "characteristic",
    "descriptor",
    "subscription",
    "id",
];

/// Fields that must stay numbers: the inverse of the rule above.
const NUMBER_FIELDS: &[&str] = &[
    "rssi",
    "mtu",
    "maximumWriteWithResponse",
    "maximumWriteWithoutResponse",
    "millis",
    "minRssi",
    "companyId",
    "protocolVersion",
    "contractVersion",
];

fn fixture_dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(kind)
}

fn fixtures(kind: &str) -> BTreeMap<String, String> {
    let dir = fixture_dir(kind);
    let mut found = BTreeMap::new();
    for entry in
        std::fs::read_dir(&dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
    {
        let path = entry.expect("a directory entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_name()
            .expect("a fixture has a name")
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&path).expect("read a fixture");
        found.insert(name, text);
    }
    assert!(!found.is_empty(), "no fixtures in {}", dir.display());
    found
}

/// Walks a fixture and asserts the invariants the other language depends on.
fn assert_wire_invariants(value: &Value, path: &str) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                let here = format!("{path}.{key}");
                if ID_FIELDS.contains(&key.as_str()) {
                    assert!(
                        item.is_string(),
                        "{here} must be a decimal string, not {item}"
                    );
                }
                if NUMBER_FIELDS.contains(&key.as_str()) {
                    assert!(
                        item.is_number() || item.is_null(),
                        "{here} must be a number or null, not {item}"
                    );
                }
                if matches!(key.as_str(), "value" | "data" | "payload") {
                    let text = item
                        .as_str()
                        .unwrap_or_else(|| panic!("{here} must be a base64 string, not {item}"));
                    assert!(
                        base64_decode(text).is_some(),
                        "{here} must be canonical base64"
                    );
                }
                assert_wire_invariants(item, &here);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                assert_wire_invariants(item, &format!("{path}[{index}]"));
            }
        }
        _ => {}
    }
}

/// Asserts that no JSON key present in the input fixture vanished after parsing and
/// re-serializing (catching misspelled optional fields that `serde` would otherwise silently drop).
fn assert_no_dropped_keys(original: &Value, reserialized: &Value, path: &str) {
    match (original, reserialized) {
        (Value::Object(orig_map), Value::Object(re_map)) => {
            for (key, orig_val) in orig_map {
                let here = format!("{path}.{key}");
                let Some(re_val) = re_map.get(key) else {
                    panic!("{here} was present in fixture but dropped on re-serialization");
                };
                assert_no_dropped_keys(orig_val, re_val, &here);
            }
        }
        (Value::Array(orig_items), Value::Array(re_items)) => {
            assert_eq!(
                orig_items.len(),
                re_items.len(),
                "{path} array length changed on round-trip"
            );
            for (idx, (orig_item, re_item)) in orig_items.iter().zip(re_items.iter()).enumerate() {
                assert_no_dropped_keys(orig_item, re_item, &format!("{path}[{idx}]"));
            }
        }
        (orig_scalar, re_scalar) => {
            assert_eq!(
                orig_scalar, re_scalar,
                "{path} scalar value changed on round-trip"
            );
        }
    }
}

fn value_of(text: &str, name: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{name} is not JSON: {error}"))
}

#[test]
fn every_request_fixture_parses_and_round_trips() {
    for (name, text) in fixtures("request") {
        let original = value_of(&text, &name);
        assert_wire_invariants(&original, &name);
        let request =
            parse_request(&text).unwrap_or_else(|error| panic!("{name} does not parse: {error}"));
        let rendered = bleng_wire::to_json(&request);
        assert_no_dropped_keys(&original, &value_of(&rendered, &name), &name);
        let again: ClientRequest = serde_json::from_str(&rendered)
            .unwrap_or_else(|error| panic!("{name} does not re-parse: {error}"));
        assert_eq!(request, again, "{name} does not round-trip");
    }
}

#[test]
fn every_frame_fixture_parses_and_round_trips() {
    for (name, text) in fixtures("frame") {
        let original = value_of(&text, &name);
        assert_wire_invariants(&original, &name);
        let frame: ServerFrame = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("{name} does not parse: {error}"));
        let rendered = bleng_wire::to_json(&frame);
        let serialized = value_of(&rendered, &name);
        if matches!(frame, ServerFrame::ScanDone { .. }) {
            assert_eq!(
                serialized, original,
                "{name} must preserve failure presence"
            );
        }
        assert_no_dropped_keys(&original, &serialized, &name);
        let again: ServerFrame = serde_json::from_str(&rendered)
            .unwrap_or_else(|error| panic!("{name} does not re-parse: {error}"));
        assert_eq!(frame, again, "{name} does not round-trip");
    }
}

/// A fixture is a contract sample, not a scratch file: both languages must be able to name every
/// one of them, so the directory only ever holds `.json` (the TypeScript test fails on a name it
/// does not expect).
#[test]
fn every_fixture_is_a_json_document() {
    for kind in ["request", "frame"] {
        for name in fixtures(kind).into_keys() {
            assert!(
                name.ends_with(".json"),
                "{kind}/{name} must be a .json fixture"
            );
        }
    }
}

/// The parser is the gate for what a fixture cannot express: an unknown request kind must not be
/// mistaken for a known one.
#[test]
fn an_unknown_request_kind_is_rejected() {
    let error = parse_request(r#"{"type":"not_a_request"}"#)
        .expect_err("an unknown request kind must not parse");
    assert!(!error.to_string().is_empty());
}
