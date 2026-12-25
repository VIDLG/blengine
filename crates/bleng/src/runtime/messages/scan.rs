use bleng_core::{ConnectionId, ScanOptions, ScanSessionId, StartScanCommand, StopScanCommand};

use super::{BlengActor, CommandRoute, OperationSpec};
use crate::{runtime::shared::OperationSubmission, waiter::WaiterSuccess};

pub(crate) struct BeginScan {
    pub(crate) submission: OperationSubmission<ScanSessionId>,
    pub(crate) options: ScanOptions,
}

pub(crate) struct BeginStop {
    pub(crate) submission: OperationSubmission,
    pub(crate) session: ScanSessionId,
}

impl OperationSpec for BeginScan {
    type Resource = ScanSessionId;
    type Output = ScanSessionId;
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) {}

    fn decode_success(
        _correlation: (),
        resource: ScanSessionId,
        success: WaiterSuccess,
    ) -> Option<ScanSessionId> {
        match success {
            WaiterSuccess::ScanStarted(scan_id) if scan_id == resource => Some(scan_id),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            actor.require_scan_available()?;
            let session_id: ScanSessionId = actor.allocate_resource_id()?.into();
            let command_id =
                actor.register_operation_waiter(&self.submission, CommandRoute::ScanStart)?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| reservations.reserve_scan_start(command_id, session_id),
                StartScanCommand {
                    command_id,
                    scan_session_id: session_id,
                    options: self.options,
                },
            )?;
            Ok(session_id)
        });
    }
}

impl OperationSpec for BeginStop {
    type Resource = ();
    type Output = ();
    type Correlation = ScanSessionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {
        self.session
    }

    fn decode_success(session: ScanSessionId, _resource: (), success: WaiterSuccess) -> Option<()> {
        match success {
            WaiterSuccess::ScanStopped(stopped_session) if stopped_session == session => Some(()),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            actor.validate_scan_stop(self.session)?;
            let command_id =
                actor.register_teardown_waiter(&self.submission, CommandRoute::ScanStop, false)?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| reservations.reserve_scan_stop(command_id),
                StopScanCommand {
                    command_id,
                    scan_session_id: self.session,
                },
            )
        });
    }
}
