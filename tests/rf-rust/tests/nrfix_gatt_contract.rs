//! The host owns these bytes. Exercise the public fixture DTOs, not a second wire model.

use std::{collections::HashSet, mem::discriminant};

use bleng_rf_rust::fixture::{FixtureCommand, FixtureEvent, verify_clean_close};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

const V1: &str = include_str!("../../peripherals/contracts/nrfix-gatt-v1.ndjson");

// Serde can ignore unknown keys or supply defaults. Check the whole JSON object in
// both directions, without making the order of its keys part of the wire contract.
fn exact<T: DeserializeOwned + Serialize>(row: &Value) -> Result<T, String> {
    let typed: T = serde_json::from_value(row.clone()).map_err(|e| e.to_string())?;
    let emitted = serde_json::to_value(&typed).map_err(|e| e.to_string())?;
    if emitted != *row {
        return Err(format!("host: {row}; fixture: {emitted}"));
    }
    Ok(typed)
}

#[test]
fn fixture_commands_and_events_preserve_the_host_contract() {
    let mut commands = HashSet::new();
    let mut events = HashSet::new();
    let mut closes = Vec::new();
    let mut last_op = None;
    for (index, line) in V1.lines().enumerate() {
        let row: Value = serde_json::from_str(line).unwrap();
        let location = format!("nrfix-gatt-v1.ndjson:{}", index + 1);
        // An ACK also has an `op`. It belongs to stdout, not stdin.
        if row.get("event").is_some() {
            let event = exact::<FixtureEvent>(&row).expect(&location);
            events.insert(discriminant(&event));
            if let FixtureEvent::Ack { op } = event {
                assert_eq!(Some(op), last_op.take());
            }
        } else if let Some(op) = row.get("op") {
            let command = exact::<FixtureCommand>(&row).expect(&location);
            commands.insert(discriminant(&command));
            last_op = Some(op.as_str().unwrap().to_owned());
        } else {
            assert_eq!(last_op.take().as_deref(), Some("finish"));
            closes.push(verify_clean_close(&row).is_ok());
        }
    }
    assert_eq!(commands.len(), 15);
    assert_eq!(events.len(), 18);
    assert_eq!(closes, [true, false]);
}

#[test]
fn dropped_or_defaulted_fields_are_contract_drift() {
    let mut rows = V1
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let mut arm = rows.find(|row| row["op"] == "arm-fault").unwrap();
    arm["handle"] = Value::Null;
    assert!(exact::<FixtureCommand>(&arm).is_err());
    let mut held = rows.find(|row| row["event"] == "fault-held").unwrap();
    held.as_object_mut().unwrap().remove("operation");
    assert!(exact::<FixtureEvent>(&held).is_err());
}
