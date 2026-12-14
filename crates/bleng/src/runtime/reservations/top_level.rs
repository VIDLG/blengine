//! Unified reservations for top-level commands that own no connection, scan, or GATT resource.
//!
//! Inventory and platform adoption both return command-correlated evidence. Each command owns
//! its early callbacks, terminal and result until retirement, even if the caller drops its waiter.

use std::collections::HashMap;

use bleng_core::{BleEvent, CommandDispatchError, CommandId, DeviceRecord, PeripheralId};

use super::super::TopLevelKind;
use crate::waiter::{WaiterError, WaiterOutcome, WaiterSuccess};

use super::{
    BufferedEventDisposition, CancellationDecision, CommandProgress, DispatchAction,
    DispatchResolution, ReconciliationFault,
};

// Split a budget of 64 active commands so stalled queries cannot consume adoption capacity.
// The waiter registry only bounds live receivers and cannot enforce this limit.
const MAX_ACTIVE_PER_KIND: usize = 32;

#[derive(Default)]
pub(in crate::runtime) struct TopLevelReservations {
    devices: TopLevelCommands<Vec<DeviceRecord>>,
    adoption: TopLevelCommands<PeripheralId>,
}

impl TopLevelReservations {
    pub(super) fn require_available(&self, kind: TopLevelKind) -> Result<(), WaiterError> {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.require_available(),
            TopLevelKind::AdoptPlatform => self.adoption.require_available(),
        }
    }

    pub(super) fn reserve(&mut self, kind: TopLevelKind, command_id: CommandId) {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.reserve(command_id, "device query"),
            TopLevelKind::AdoptPlatform => self.adoption.reserve(command_id, "platform adoption"),
        }
    }

    pub(super) fn progress(
        &self,
        kind: TopLevelKind,
        command_id: CommandId,
    ) -> Option<&CommandProgress> {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.progress(command_id),
            TopLevelKind::AdoptPlatform => self.adoption.progress(command_id),
        }
    }

    pub(super) fn progress_mut(
        &mut self,
        kind: TopLevelKind,
        command_id: CommandId,
    ) -> Option<&mut CommandProgress> {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.progress_mut(command_id),
            TopLevelKind::AdoptPlatform => self.adoption.progress_mut(command_id),
        }
    }

    pub(super) fn request_cancellation(
        &self,
        kind: TopLevelKind,
        command_id: CommandId,
    ) -> Option<CancellationDecision> {
        self.progress(kind, command_id)
            .map(|_| CancellationDecision::NotCancellable)
    }

    pub(super) fn gate_event(
        &mut self,
        kind: TopLevelKind,
        event: BleEvent,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.gate_event(event, devices_owner),
            TopLevelKind::AdoptPlatform => self.adoption.gate_event(event, adoption_owner),
        }
    }

    pub(super) fn record_event(&mut self, event: &BleEvent) {
        match event {
            BleEvent::DevicesListed {
                command_id,
                devices,
            } => self.devices.record_evidence(*command_id, devices),
            BleEvent::PlatformPeerAdopted {
                command_id,
                peripheral_id,
            } => self.adoption.record_evidence(*command_id, peripheral_id),
            _ => {}
        }
    }

    pub(super) fn resolve_dispatch(
        &mut self,
        kind: TopLevelKind,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
    ) -> Option<DispatchResolution> {
        match kind {
            TopLevelKind::DevicesQuery => self.devices.resolve_dispatch(command_id, result),
            TopLevelKind::AdoptPlatform => self.adoption.resolve_dispatch(command_id, result),
        }
    }

    pub(super) fn waiter_result(
        &self,
        kind: TopLevelKind,
        command_id: CommandId,
    ) -> Option<WaiterOutcome> {
        match kind {
            TopLevelKind::DevicesQuery => {
                if let Err(error) = self.devices.progress(command_id)?.terminal_result()? {
                    return Some(Err(error));
                }
                Some(Ok(WaiterSuccess::DevicesListed(
                    self.devices.evidence(command_id)?.clone(),
                )))
            }
            TopLevelKind::AdoptPlatform => {
                if let Err(error) = self.adoption.progress(command_id)?.terminal_result()? {
                    return Some(Err(error));
                }
                Some(Ok(WaiterSuccess::PlatformPeerAdopted(
                    *self.adoption.evidence(command_id)?,
                )))
            }
        }
    }

    pub(super) fn retire_completed(&mut self) -> impl Iterator<Item = CommandId> {
        self.devices
            .retire_completed()
            .chain(self.adoption.retire_completed())
    }
}

fn terminal_owner(event: &BleEvent) -> Option<CommandId> {
    match event {
        BleEvent::CommandCompleted { command_id, .. } => Some(*command_id),
        _ => None,
    }
}

fn devices_owner(event: &BleEvent) -> Option<CommandId> {
    match event {
        BleEvent::DevicesListed { command_id, .. } => Some(*command_id),
        _ => terminal_owner(event),
    }
}

fn adoption_owner(event: &BleEvent) -> Option<CommandId> {
    match event {
        BleEvent::PlatformPeerAdopted { command_id, .. } => Some(*command_id),
        _ => terminal_owner(event),
    }
}

struct TopLevelCommands<E> {
    reserved: HashMap<CommandId, TopLevelReservation<E>>,
}

struct TopLevelReservation<E> {
    progress: CommandProgress,
    evidence: Option<E>,
}

impl<E> Default for TopLevelCommands<E> {
    fn default() -> Self {
        Self {
            reserved: HashMap::new(),
        }
    }
}

impl<E> TopLevelCommands<E> {
    fn require_available(&self) -> Result<(), WaiterError> {
        if self.reserved.len() >= MAX_ACTIVE_PER_KIND {
            return Err(WaiterError::OperationBusy);
        }
        Ok(())
    }

    fn reserve(&mut self, command_id: CommandId, command: &str) {
        assert!(
            self.require_available().is_ok(),
            "validated {command} exceeds reservation capacity"
        );
        let previous = self.reserved.insert(
            command_id,
            TopLevelReservation {
                progress: CommandProgress::new(command_id),
                evidence: None,
            },
        );
        assert!(previous.is_none(), "duplicate {command} reservation");
    }

    fn gate_event(
        &mut self,
        event: BleEvent,
        owner: impl Fn(&BleEvent) -> Option<CommandId>,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        let Some(command_id) = owner(&event) else {
            return Ok(Some(event));
        };
        if let Some(progress) = self.progress_mut(command_id)
            && progress.is_awaiting_dispatch_result()
        {
            progress.buffer_dispatch_pending_event(event)?;
            return Ok(None);
        }
        Ok(Some(event))
    }

    fn resolve_dispatch(
        &mut self,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
    ) -> Option<DispatchResolution> {
        if result.is_ok() {
            return Some(self.progress_mut(command_id)?.resolve_accepted_dispatch());
        }
        let mut reserved = self.reserved.remove(&command_id)?;
        Some(
            reserved
                .progress
                .resolve_rejected_dispatch(DispatchAction::NoAction, |_| {
                    BufferedEventDisposition::Discard
                }),
        )
    }

    fn progress(&self, command_id: CommandId) -> Option<&CommandProgress> {
        Some(&self.reserved.get(&command_id)?.progress)
    }

    fn progress_mut(&mut self, command_id: CommandId) -> Option<&mut CommandProgress> {
        Some(&mut self.reserved.get_mut(&command_id)?.progress)
    }

    fn evidence(&self, command_id: CommandId) -> Option<&E> {
        self.reserved.get(&command_id)?.evidence.as_ref()
    }

    fn record_evidence(&mut self, command_id: CommandId, evidence: &E)
    where
        E: Clone,
    {
        if let Some(reserved) = self.reserved.get_mut(&command_id) {
            reserved.evidence.get_or_insert_with(|| evidence.clone());
        }
    }

    fn retire_completed(&mut self) -> impl Iterator<Item = CommandId> {
        self.reserved
            .extract_if(|_, reserved| reserved.progress.is_complete(reserved.evidence.is_some()))
            .map(|(command_id, reserved)| {
                reserved.progress.confirm_completed();
                command_id
            })
    }
}
