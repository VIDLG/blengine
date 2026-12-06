//! Unified reservations for top-level commands that own no connection, scan, or GATT resource.
//!
//! Adapter power, device inventory, platform peer adoption, and companion association share one
//! single-slot lifecycle per kind — reserve one slot, withhold early callbacks until dispatch is
//! reconciled, record one terminal, retire once — and differ only in domain evidence and waiter
//! answer. None of them is withdrawable after native dispatch (`NotCancellable`).

use bleng_core::{BleEvent, CommandDispatchError, CommandId, DeviceRecord, PeripheralId};

use super::super::TopLevelKind;
use crate::waiter::{WaiterError, WaiterOutcome, WaiterSuccess};

use super::{
    BufferedEventDisposition, CancellationDecision, CommandProgress, DispatchAction,
    DispatchResolution, ReconciliationFault,
};

#[derive(Default)]
pub(in crate::runtime) struct TopLevelReservations {
    devices: TopLevelCommand<Vec<DeviceRecord>>,
    adoption: TopLevelCommand<PeripheralId>,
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
        match kind {
            TopLevelKind::DevicesQuery => self.devices.request_cancellation(command_id),
            TopLevelKind::AdoptPlatform => self.adoption.request_cancellation(command_id),
        }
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
            } => self.devices.record_evidence(*command_id, devices.clone()),
            BleEvent::PlatformPeerAdopted {
                command_id,
                peripheral_id,
            } => self.adoption.record_evidence(*command_id, *peripheral_id),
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
        [
            self.devices.retire_completed(true),
            self.adoption.retire_completed(true),
        ]
        .into_iter()
        .flatten()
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

struct TopLevelCommand<E = ()> {
    reserved: Option<TopLevelReservation<E>>,
}

struct TopLevelReservation<E> {
    progress: CommandProgress,
    evidence: Option<E>,
}

impl<E> Default for TopLevelCommand<E> {
    fn default() -> Self {
        Self { reserved: None }
    }
}

impl<E> TopLevelCommand<E> {
    fn require_available(&self) -> Result<(), WaiterError> {
        if self.reserved.is_some() {
            return Err(WaiterError::OperationBusy);
        }
        Ok(())
    }

    fn reserve(&mut self, command_id: CommandId, command: &str) {
        assert!(
            self.require_available().is_ok(),
            "validated {command} is already reserved"
        );
        self.reserved = Some(TopLevelReservation {
            progress: CommandProgress::new(command_id),
            evidence: None,
        });
    }

    fn gate_event(
        &mut self,
        event: BleEvent,
        owner: impl Fn(&BleEvent) -> Option<CommandId>,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        let Some(command_id) = owner(&event) else {
            return Ok(Some(event));
        };
        let Some(reserved) = self.reserved_for_cmd_mut(command_id) else {
            return Ok(Some(event));
        };
        if reserved.progress.is_awaiting_dispatch_result() {
            reserved.progress.buffer_dispatch_pending_event(event)?;
            return Ok(None);
        }
        Ok(Some(event))
    }

    fn resolve_dispatch(
        &mut self,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
    ) -> Option<DispatchResolution> {
        let resolution = {
            let progress = &mut self.reserved_for_cmd_mut(command_id)?.progress;
            if result.is_ok() {
                progress.resolve_accepted_dispatch()
            } else {
                progress.resolve_rejected_dispatch(DispatchAction::NoAction, |_| {
                    BufferedEventDisposition::Discard
                })
            }
        };
        if result.is_err() {
            self.reserved = None;
        }
        Some(resolution)
    }

    fn request_cancellation(&self, command_id: CommandId) -> Option<CancellationDecision> {
        self.reserved_for_cmd(command_id)
            .map(|_| CancellationDecision::NotCancellable)
    }

    fn progress(&self, command_id: CommandId) -> Option<&CommandProgress> {
        Some(&self.reserved_for_cmd(command_id)?.progress)
    }

    fn progress_mut(&mut self, command_id: CommandId) -> Option<&mut CommandProgress> {
        Some(&mut self.reserved_for_cmd_mut(command_id)?.progress)
    }

    fn evidence(&self, command_id: CommandId) -> Option<&E> {
        self.reserved_for_cmd(command_id)?.evidence.as_ref()
    }

    fn record_evidence(&mut self, command_id: CommandId, evidence: E) {
        if let Some(reserved) = self.reserved_for_cmd_mut(command_id)
            && reserved.evidence.is_none()
        {
            reserved.evidence = Some(evidence);
        }
    }

    fn retire_completed(&mut self, requires_evidence: bool) -> Option<CommandId> {
        let reserved = self.reserved.as_ref()?;
        let evidence_ready = !requires_evidence || reserved.evidence.is_some();
        if !reserved.progress.is_complete(evidence_ready) {
            return None;
        }
        let command_id = reserved.progress.command_id();
        reserved.progress.confirm_completed();
        self.reserved = None;
        Some(command_id)
    }

    fn reserved_for_cmd(&self, command_id: CommandId) -> Option<&TopLevelReservation<E>> {
        self.reserved
            .as_ref()
            .filter(|reserved| reserved.progress.owns_command(command_id))
    }

    fn reserved_for_cmd_mut(
        &mut self,
        command_id: CommandId,
    ) -> Option<&mut TopLevelReservation<E>> {
        self.reserved
            .as_mut()
            .filter(|reserved| reserved.progress.owns_command(command_id))
    }
}
