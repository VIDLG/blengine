//! Android bonding state machine.

use bleng_backend_kit::timer::WatchdogSlot;
use bleng_core::{BleErrorCategory, BleEvent, BondState, CommandId, ConnectionId};

use crate::io::NativeAction;

/// One accepted bond request waiting for the platform's own state broadcast.
#[derive(Debug)]
pub(crate) struct PendingBond {
    pub(crate) command: CommandId,
    pub(crate) connection: u64,
    pub(crate) kind: BondRequestKind,
    /// Process-unique monotonic token binding any staged Java PIN to this exact request.
    pub(crate) pin_token: i64,
    pub(crate) watchdog: WatchdogSlot<()>,
}

/// Which direction a pending bond request is going; the terminal state differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BondRequestKind {
    Create,
    Remove,
}

/// A platform bond state change, forwarded by the seam's broadcast receiver.
///
/// Returns any native cleanup actions (such as `UnwatchBonds`) to run after releasing the mutex.
pub(crate) fn on_bond_state(
    state: &mut crate::model::State,
    address: &str,
    native_state: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let mut actions = Vec::new();
    let Some(platform_state) = crate::mapper::bond_state(native_state) else {
        return actions;
    };
    let normalized = address.trim().to_uppercase();
    let pending = state
        .pending_bonds
        .get(&normalized)
        .map(|pending| (pending.command, pending.connection, pending.kind));
    let connection = pending
        .and_then(|(_, connection, kind)| {
            (kind == BondRequestKind::Remove || state.links.contains_key(&connection))
                .then_some(connection)
        })
        .or_else(|| {
            state
                .links
                .iter()
                .find(|(_, link)| link.address == normalized)
                .map(|(id, _)| *id)
        });
    let Some(connection) = connection else {
        return actions;
    };
    let connection_id = ConnectionId { value: connection };
    events.push(BleEvent::BondStateChanged {
        command_id: pending.map(|(command, _, _)| command),
        connection_id,
        state: platform_state,
    });
    let Some((command, _, kind)) = pending else {
        return actions;
    };
    let (finished, error) = match (kind, platform_state) {
        (_, BondState::Bonding) => {
            // Pairing dialog is actively progressing; refresh the bond watchdog budget.
            let _ = state.refresh_pending_bond_watchdog(&normalized);
            (false, None)
        }
        (BondRequestKind::Create, BondState::Bonded) => (true, None),
        (BondRequestKind::Remove, BondState::None) => (true, None),
        (BondRequestKind::Create, BondState::None) => (
            true,
            Some(bleng_backend_kit::event_error(
                BleErrorCategory::Connection,
                "Android ended the bond attempt without a bond",
            )),
        ),
        (BondRequestKind::Remove, BondState::Bonded) => (false, None),
    };
    if !finished {
        return actions;
    }
    if let Some(removed) = state.remove_pending_bond(&normalized)
        && removed.kind == BondRequestKind::Create
    {
        actions.push(NativeAction::ClearPendingPin {
            address: normalized,
            token: removed.pin_token,
        });
    }
    events.push(bleng_backend_kit::command_completed(command, error));
    if state.pending_bonds.is_empty() {
        actions.push(NativeAction::UnwatchBonds);
    }
    actions
}

/// Whether the bond-state receiver should be registered: exactly while a request waits for the
/// platform's broadcast. The seam reconciles the receiver against this, never against an edge.
pub(crate) fn wants_bond_watch(state: &crate::model::State) -> bool {
    !state.disposed && !state.pending_bonds.is_empty()
}
