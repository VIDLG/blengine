//! Adapter snapshot refresh, watch policy, and radio/permission availability transitions.

use bleng_backend_kit::{command_completed, event_error};
use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleErrorCategory, BleEvent, ConnectionId,
    ConnectionStateResult,
};

use crate::io::NativeAction;
use crate::jni_bridge::{self, BridgeError};
use crate::link::LinkPhase;
use crate::model::{Shared, State};

/// Whether the adapter-state receiver should be registered: while initializing or initialized,
/// and never after disposal.
pub(crate) fn wants_adapter_watch(state: &State) -> bool {
    !state.disposed && (state.initializing || state.initialized)
}

/// Returns the typed availability error if `snapshot` cannot admit a scan.
pub(crate) fn scan_availability_error(
    snapshot: &AdapterSnapshot,
) -> Option<bleng_core::BleEventError> {
    if !matches!(
        snapshot.scan_authorization,
        AuthorizationState::Authorized | AuthorizationState::NotRequired
    ) {
        return Some(event_error(
            BleErrorCategory::Permission,
            "the scan permission is not granted to this app",
        ));
    }
    if snapshot.state != AdapterState::PoweredOn {
        return Some(event_error(
            BleErrorCategory::AdapterUnavailable,
            "the Bluetooth adapter is not powered on",
        ));
    }
    None
}

/// Returns the typed availability error if `snapshot` cannot admit a connection.
pub(crate) fn connection_availability_error(
    snapshot: &AdapterSnapshot,
) -> Option<bleng_core::BleEventError> {
    if !matches!(
        snapshot.connection_authorization,
        AuthorizationState::Authorized | AuthorizationState::NotRequired
    ) {
        return Some(event_error(
            BleErrorCategory::Permission,
            "the connect permission is not granted to this app",
        ));
    }
    if snapshot.state != AdapterState::PoweredOn {
        return Some(event_error(
            BleErrorCategory::AdapterUnavailable,
            "the Bluetooth adapter is not powered on",
        ));
    }
    None
}

/// Reads the live adapter snapshot outside the state lock and folds any transition into state.
pub(crate) fn refresh_adapter_with(
    shared: &Shared,
    read: impl FnOnce() -> Result<AdapterSnapshot, BridgeError>,
) -> Option<AdapterSnapshot> {
    // JNI may re-enter through the adapter receiver. Never hold the state lock across it.
    let revision = shared.lock().adapter_revision;
    let read = match read() {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            tracing::warn!(
                target: "bleng_backend_android::adapter",
                detail = ?error,
                "cannot read the adapter snapshot"
            );
            None
        }
    };
    let (adapter, actions) = shared.act(|state, events| {
        if state.adapter_revision != revision || state.disposed {
            return (state.adapter.clone(), Vec::new());
        }
        adopt_adapter_with_actions(state, events, read)
    });
    jni_bridge::execute_actions(shared, &actions);
    adapter
}

/// Handles an unsolicited `ACTION_STATE_CHANGED` broadcast from Android's `BluetoothAdapter`.
pub(crate) fn on_adapter_state_changed(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    snapshot: AdapterSnapshot,
) -> Vec<NativeAction> {
    let (_, actions) = adopt_adapter_with_actions(state, events, Some(snapshot));
    actions
}

/// Radio loss retires all work. While powered on, SCAN and CONNECT authorize independent work.
pub(crate) fn adopt_adapter_with_actions(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    read: Option<AdapterSnapshot>,
) -> (Option<AdapterSnapshot>, Vec<NativeAction>) {
    let mut actions = Vec::new();
    let Some(snapshot) = read else {
        return (state.adapter.clone(), actions);
    };
    state.adapter_revision = state.adapter_revision.wrapping_add(1);
    let changed = state.adapter.as_ref() != Some(&snapshot);
    if changed {
        state.adapter = Some(snapshot.clone());
        events.push(BleEvent::AdapterSnapshotChanged {
            command_id: None,
            snapshot: snapshot.clone(),
        });
    }
    let radio_lost = snapshot.state != AdapterState::PoweredOn;
    let denied = |authorization| {
        !matches!(
            authorization,
            AuthorizationState::Authorized | AuthorizationState::NotRequired
        )
    };
    if radio_lost || denied(snapshot.scan_authorization) {
        let scan_error = if radio_lost {
            event_error(
                BleErrorCategory::AdapterUnavailable,
                "the Android Bluetooth adapter became unavailable",
            )
        } else {
            event_error(BleErrorCategory::Permission, "Android scan permission lost")
        };
        if let Some(pending) = state.scan_start.as_mut()
            && state.scans.active().map(|scan| scan.session_id) == Some(pending.session)
        {
            let _ = state.scans.take_active();
            if pending.failure.is_none() {
                pending.failure = Some(crate::scan::PendingScanFailure::AdapterUnavailable(
                    scan_error.clone(),
                ));
            }
        } else if state.scans.fail_active(scan_error, events)
            && let Some(client) = state.scan_client.take()
        {
            actions.push(NativeAction::StopScan(client));
        }
    }
    if radio_lost || denied(snapshot.connection_authorization) {
        let link_error = if radio_lost {
            event_error(
                BleErrorCategory::Connection,
                "the Android Bluetooth adapter became unavailable during the link",
            )
        } else {
            event_error(
                BleErrorCategory::Permission,
                "Android connection permission lost",
            )
        };
        let timers = state.timers.clone();
        let link_ids: Vec<u64> = state.links.keys().copied().collect();
        for id in link_ids {
            let connection_id = ConnectionId { value: id };
            let Some(mut link) = state.remove_link(id) else {
                continue;
            };
            link.retire_all(id, timers.as_ref(), &link_error, &link_error, events);
            match link.phase {
                LinkPhase::Connecting => {
                    if let Some(connect_command) = link.connect_command {
                        bleng_backend_kit::push_connect_failed(
                            events,
                            connect_command,
                            connection_id,
                            link_error.clone(),
                        );
                    }
                }
                LinkPhase::Disconnecting { command } => {
                    bleng_backend_kit::push_disconnect_succeeded(events, command, connection_id);
                }
                LinkPhase::Connected => {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: None,
                        connection_id,
                        result: ConnectionStateResult::Err {
                            error: link_error.clone(),
                        },
                    });
                }
            }
            actions.push(NativeAction::ReleaseClient(link.client));
        }
        if !state.pending_bonds.is_empty() {
            for (address, mut pending) in state.pending_bonds.drain() {
                pending.watchdog.disarm(timers.as_ref(), pending.connection);
                events.push(command_completed(pending.command, Some(link_error.clone())));
                actions.push(NativeAction::ClearPendingPin {
                    address,
                    token: pending.pin_token,
                });
            }
            actions.push(NativeAction::UnwatchBonds);
        }
    }
    (state.adapter.clone(), actions)
}
