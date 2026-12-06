//! Companion-device presence, from the platform-bound service to the owner's event lane.

use bleng_core::BleEvent;

use crate::model::State;

/// Publishes one platform companion-presence transition.
///
/// `None` means the transition was not publishable: the backend is not ready, the platform gave no
/// usable address, or the id space is exhausted.
pub(crate) fn publish(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    address: &str,
    local_name: Option<String>,
    present: bool,
) -> Option<()> {
    if state.disposed || !state.initialized {
        return None;
    }
    let normalized = address.trim().to_uppercase();
    if normalized.is_empty() {
        return None;
    }
    let id = state.peripheral_id(&normalized)?;
    events.push(BleEvent::CompanionPresenceChanged {
        present,
        key: id.value.to_string(),
        local_name,
    });
    Some(())
}

#[cfg(test)]
#[path = "companion_tests.rs"]
mod tests;
