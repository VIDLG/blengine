use bleng_core::BleErrorCategory;

use super::BridgeError;

#[test]
fn a_missing_context_is_an_invalid_state_terminal() {
    let error = BridgeError::Missing("no context".to_owned()).into_event_error();
    assert_eq!(error.category, BleErrorCategory::InvalidState);
    assert_eq!(error.message, "no context");
}

#[test]
fn everything_else_is_a_backend_failure() {
    let error = BridgeError::Failed("boom".to_owned()).into_event_error();
    assert_eq!(error.category, BleErrorCategory::Backend);
}
