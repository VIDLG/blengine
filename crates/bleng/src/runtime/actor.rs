//! Actor root: serialized orchestration, reservation admission, and caller settlement.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Weak},
};

use bleng_core::CancelOutcome;
use bleng_core::{
    BackendGate, BleEvent, CommandDispatchError, CommandId, ConnectionId, GattCharacteristicId,
    GattDescriptorId, GattSessionId, PeripheralId, ScanSessionId, SubscriptionId,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    lanes::ObservationRouter,
    waiter::{WaiterCloseReason, WaiterError, WaiterRegistry},
};

use super::{
    CommandRoute, RuntimeLifecycle, RuntimePhase, TopLevelKind,
    messages::{BeginItem, CancellationResolved, DispatchResolved, InboxItem, InternalCompletion},
    reservations::{
        CancellationDecision, CancellationStart, DispatchAction, GattAccess, PublicationDecision,
        ReconciliationFault, ReservationCoordinator, is_connection_lost,
    },
    shared::{IdGenerator, OperationSubmission},
};

#[cfg(test)]
#[path = "tests/actor.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/actor_support.rs"]
mod test_support;

#[cfg(test)]
pub(super) use test_support::{
    BeginInitializeAfterCleanup, BeginInitializeWithBlockedReservation, CancelledConnectionLeaf,
    CancelledLeafKind, CancelledRediscovery, HoldActor, TestActorFn,
};

/// Cloneable handle to the single [`BlengActor`] FIFO inbox and bounded permit pools.
#[derive(Clone)]
pub(crate) struct ActorHandle {
    pub(super) inbox_tx: mpsc::UnboundedSender<InboxItem>,
    pub(super) cmd_permits: Arc<Semaphore>,
    pub(super) ingress_permits: super::IngressPermits,
    pub(super) shutdown_token: CancellationToken,
}

impl ActorHandle {
    pub(super) fn submit_begin(
        &self,
        item: BeginItem,
    ) -> Result<Weak<OwnedSemaphorePermit>, TrySendBeginError> {
        let Ok(permit) = Arc::clone(&self.cmd_permits).try_acquire_owned() else {
            return Err(TrySendBeginError::Full);
        };
        let permit = Arc::new(permit);
        let withdrawal = if item.scope.is_some() && item.cancellable {
            Arc::downgrade(&permit)
        } else {
            Weak::new()
        };
        if self.inbox_tx.send(InboxItem::Begin(item, permit)).is_err() {
            return Err(TrySendBeginError::Closed);
        }
        Ok(withdrawal)
    }

    pub(super) async fn request_cancellation(
        &self,
        command_id: CommandId,
    ) -> Result<CancellationStart, WaiterError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .inbox_tx
            .send(InboxItem::RequestCancellation {
                command_id,
                reply: reply_tx,
            })
            .is_err()
        {
            return Err(WaiterError::TransportFault);
        }
        reply_rx.await.unwrap_or(Err(WaiterError::TransportFault))
    }
}

pub(super) enum TrySendBeginError {
    Full,
    Closed,
}

/// Single serialized owner of Bleng orchestration state.
pub(crate) struct BlengActor {
    pub(super) observations: Arc<ObservationRouter>,
    inbox_tx: mpsc::UnboundedSender<InboxItem>,
    lifecycle: Arc<RuntimeLifecycle>,
    waiters: WaiterRegistry,
    resource_id_gen: Arc<IdGenerator>,
    reservations: ReservationCoordinator,
    /// Same-connection submissions waiting for that connection's in-flight dispatch to answer, in
    /// submission order. Each keeps its submission permit, so the queue is bounded by it.
    parked: std::collections::VecDeque<(BeginItem, Arc<OwnedSemaphorePermit>)>,
}

impl BlengActor {
    pub(super) fn new(
        observations: Arc<ObservationRouter>,
        inbox_tx: mpsc::UnboundedSender<InboxItem>,
        lifecycle: Arc<RuntimeLifecycle>,
        resource_id_gen: Arc<IdGenerator>,
    ) -> Self {
        Self {
            observations,
            inbox_tx,
            lifecycle,
            waiters: WaiterRegistry::new(),
            resource_id_gen,
            reservations: ReservationCoordinator::default(),
            parked: std::collections::VecDeque::new(),
        }
    }

    pub(super) async fn run(
        mut self,
        mut inbox_rx: mpsc::UnboundedReceiver<InboxItem>,
        shutdown_token: CancellationToken,
    ) {
        loop {
            tokio::select! {
                biased;
                item = inbox_rx.recv() => {
                    let Some(item) = item else {
                        break;
                    };
                    #[cfg(test)]
                    if let InboxItem::Test(run) = item {
                        let parked_before = self.parked.len();
                        run(&mut self).await;
                        if !self.parked.is_empty() && self.parked.len() == parked_before {
                            self.admit_parked();
                        }
                        continue;
                    }
                    self.handle_inbox_item(item);
                }
                _ = shutdown_token.cancelled() => {
                    while let Ok(item) = inbox_rx.try_recv() {
                        #[cfg(test)]
                        if let InboxItem::Test(run) = item {
                            let parked_before = self.parked.len();
                            run(&mut self).await;
                            if !self.parked.is_empty() && self.parked.len() == parked_before {
                                self.admit_parked();
                            }
                            continue;
                        }
                        self.handle_inbox_item(item);
                    }
                    break;
                }
            }
        }
        // Whatever is still parked is admitted now; with the lifecycle no longer open each one
        // answers through its own submission instead of being dropped unanswered.
        for (item, _permit) in std::mem::take(&mut self.parked) {
            (item.run)(&mut self);
        }
    }

    /// Parks a same-connection submission behind that connection's unanswered dispatch, or
    /// behind an earlier parked submission for it (submission order is preserved per connection).
    fn should_park(&self, scope: Option<ConnectionId>) -> bool {
        scope.is_some_and(|connection| {
            self.parked
                .iter()
                .any(|(parked, _)| parked.scope == Some(connection))
                || self.reservations.connection_awaits_dispatch(connection)
        })
    }

    /// Admits parked submissions, oldest first, whose connection no longer awaits a dispatch
    /// answer. Admitting one usually dispatches it, which blocks that connection's later entries
    /// again until the new dispatch answers.
    fn admit_parked(&mut self) {
        let mut blocked: Vec<ConnectionId> = Vec::new();
        let mut keep = std::collections::VecDeque::new();
        for (item, permit) in std::mem::take(&mut self.parked) {
            let connection = item.scope.expect("only scoped submissions park");
            if blocked.contains(&connection)
                || self.reservations.connection_awaits_dispatch(connection)
            {
                if !blocked.contains(&connection) {
                    blocked.push(connection);
                }
                keep.push_back((item, permit));
                continue;
            }
            (item.run)(self);
            drop(permit);
        }
        self.parked = keep;
    }

    fn handle_inbox_item(&mut self, item: InboxItem) {
        match item {
            InboxItem::Begin(item, permit) => {
                if self.should_park(item.scope) {
                    self.parked.push_back((item, permit));
                    return;
                }
                let _permit = permit;
                (item.run)(self);
            }
            InboxItem::WithdrawParked(permit) => {
                // The original Begin precedes this notice in the FIFO. It may already have
                // left the queue, in which case only the notice still holds the permit.
                self.parked.retain(|(_, held)| !Arc::ptr_eq(held, &permit));
            }
            InboxItem::RequestCancellation { command_id, reply } => {
                let _ = reply.send(self.request_operation_cancellation(command_id));
            }
            InboxItem::Ingress(event, permit) => {
                let _permit: OwnedSemaphorePermit = permit;
                self.handle_ingress_event(event);
            }
            InboxItem::Internal(internal) => match internal {
                InternalCompletion::DispatchResolved(message) => {
                    self.handle_dispatch_result(message.id, message.result);
                    if !self.parked.is_empty() {
                        self.admit_parked();
                    }
                }
                InternalCompletion::CancellationResolved(message) => {
                    self.handle_cancellation_result(message.id, message.result);
                }
            },
            #[cfg(test)]
            InboxItem::Test(_) => unreachable!("InboxItem::Test is handled in BlengActor::run"),
        }
    }

    delegate::delegate! {
        to self.lifecycle {
            pub(super) fn require_open(&self) -> Result<(), WaiterError>;
        }

        to self.resource_id_gen {
            #[call(allocate)]
            pub(super) fn allocate_resource_id(&mut self) -> Result<u64, WaiterError>;
        }

        to self.reservations {
            pub(super) fn require_initialized(&self) -> Result<(), WaiterError>;
            pub(super) fn require_not_started(&self) -> Result<(), WaiterError>;
            pub(super) fn require_top_level_available(&self, kind: TopLevelKind) -> Result<(), WaiterError>;
            pub(super) fn require_peripheral_available(&self, peripheral_id: PeripheralId) -> Result<(), WaiterError>;
            pub(super) fn validate_disconnect(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_gatt_discovery(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_connection_io(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_descriptor_access(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                descriptor_id: GattDescriptorId,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_gatt_access(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                access: GattAccess,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_notification_enable(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_notification_disable(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                subscription_id: SubscriptionId,
            ) -> Result<(PeripheralId, GattCharacteristicId), WaiterError>;
            pub(super) fn require_scan_available(&self) -> Result<(), WaiterError>;
            pub(super) fn validate_scan_stop(&self, session_id: ScanSessionId) -> Result<(), WaiterError>;
        }
    }

    pub(super) fn value_callback_mode(&self) -> Result<bleng_core::ValueCallbackMode, WaiterError> {
        Ok(self
            .lifecycle
            .gate_for_dispatch()?
            .capabilities()
            .value_callbacks)
    }

    pub(super) fn admit_operation<R>(
        &mut self,
        submission: OperationSubmission<R>,
        run: impl FnOnce(&mut Self) -> Result<R, WaiterError>,
    ) {
        let result = (|| {
            self.require_open()?;
            run(self)
        })();
        submission.resolve(result);
    }

    pub(super) fn dispatch_command<R, C: Into<bleng_core::BleCommand> + Send + 'static>(
        &mut self,
        submission: &OperationSubmission<R>,
        command_id: CommandId,
        reserve: impl FnOnce(&mut ReservationCoordinator),
        command: C,
    ) -> Result<(), WaiterError> {
        self.launch_dispatch(submission, command_id, reserve, move |gate| {
            gate.dispatch(command)
        })
    }

    pub(super) fn admit_top_level<C: Into<bleng_core::BleCommand> + Send + 'static>(
        &mut self,
        submission: OperationSubmission,
        kind: TopLevelKind,
        build: impl FnOnce(CommandId) -> C,
    ) {
        self.admit_operation(submission.clone(), |actor| {
            actor.require_initialized()?;
            actor.require_top_level_available(kind)?;
            let command_id =
                actor.register_operation_waiter(&submission, CommandRoute::TopLevel(kind))?;
            actor.dispatch_command(
                &submission,
                command_id,
                |reservations| reservations.reserve_top_level(kind, command_id),
                build(command_id),
            )
        });
    }

    pub(super) fn admit_validated_io<C: Into<bleng_core::BleCommand> + Send + 'static>(
        &mut self,
        submission: OperationSubmission,
        connection_id: ConnectionId,
        validate: impl FnOnce(&Self) -> Result<PeripheralId, WaiterError>,
        kind: super::reservations::IoKind,
        build: impl FnOnce(CommandId) -> C,
    ) {
        self.admit_operation(submission.clone(), |actor| {
            actor.require_initialized()?;
            let peripheral_id = validate(actor)?;
            let command_id = actor.register_waiter_with_policy(
                &submission,
                CommandRoute::Connection { connection_id },
                !kind.survives_disconnect(),
            )?;
            actor.dispatch_command(
                &submission,
                command_id,
                |reservations| reservations.reserve_io(peripheral_id, command_id, kind),
                build(command_id),
            )
        });
    }

    pub(super) fn admit_connection_io<C: Into<bleng_core::BleCommand> + Send + 'static>(
        &mut self,
        submission: OperationSubmission,
        connection_id: ConnectionId,
        kind: super::reservations::IoKind,
        build: impl FnOnce(CommandId) -> C,
    ) {
        self.admit_validated_io(
            submission,
            connection_id,
            |actor| actor.validate_connection_io(connection_id),
            kind,
            build,
        );
    }

    pub(super) fn register_operation_waiter<R>(
        &mut self,
        submission: &OperationSubmission<R>,
        route: CommandRoute,
    ) -> Result<CommandId, WaiterError> {
        let fails_on_disconnect = matches!(route, CommandRoute::Connection { .. });
        self.register_waiter_with_policy(submission, route, fails_on_disconnect)
    }

    pub(super) fn register_disconnect_waiter(
        &mut self,
        submission: &OperationSubmission,
        connection_id: ConnectionId,
    ) -> Result<CommandId, WaiterError> {
        self.register_waiter_with_policy(
            submission,
            CommandRoute::Connection { connection_id },
            false,
        )
    }

    fn register_waiter_with_policy<R>(
        &mut self,
        submission: &OperationSubmission<R>,
        route: CommandRoute,
        fails_on_disconnect: bool,
    ) -> Result<CommandId, WaiterError> {
        if !submission.state.is_cancelled() {
            self.waiters.register_sender(
                submission.id,
                fails_on_disconnect,
                submission.state.result_tx.clone(),
            )?;
            self.reservations.register_command(submission.id, route);
        }
        Ok(submission.id)
    }

    pub(super) fn launch_dispatch<Resource>(
        &mut self,
        submission: &OperationSubmission<Resource>,
        command_id: CommandId,
        reserve: impl FnOnce(&mut ReservationCoordinator),
        dispatch: impl FnOnce(Arc<BackendGate>) -> Result<(), CommandDispatchError> + Send + 'static,
    ) -> Result<(), WaiterError> {
        let gate = match self.lifecycle.gate_for_dispatch() {
            Ok(gate) => gate,
            Err(error) => {
                self.waiters.discard(command_id);
                self.reservations.remove_commands([command_id]);
                return Err(error);
            }
        };
        if !submission.try_claim() {
            self.waiters.cancel(command_id);
            self.reservations.remove_commands([command_id]);
            return Err(WaiterError::Cancelled);
        }
        reserve(&mut self.reservations);
        let completion = self.reservations.attach_completion_observer(command_id);
        submission.observe_completion(completion);
        let lifecycle = Arc::clone(&self.lifecycle);
        let inbox_tx = self.inbox_tx.clone();
        tokio::task::spawn_blocking(move || {
            match catch_unwind(AssertUnwindSafe(|| dispatch(gate))) {
                Ok(result) => {
                    if inbox_tx
                        .send(InboxItem::Internal(InternalCompletion::DispatchResolved(
                            DispatchResolved {
                                id: command_id,
                                result,
                            },
                        )))
                        .is_err()
                        && lifecycle.is_open()
                    {
                        lifecycle.fault();
                    }
                }
                Err(_) => lifecycle.fault(),
            }
        });
        Ok(())
    }

    pub(super) fn request_operation_cancellation(
        &mut self,
        command_id: CommandId,
    ) -> Result<CancellationStart, WaiterError> {
        self.require_open()?;
        if let Some(position) = self
            .parked
            .iter()
            .position(|(item, _)| item.command_id == command_id)
        {
            if !self.parked[position].0.cancellable {
                return Ok(CancellationStart::Answered(CancelOutcome::NotCancellable));
            }
            let (item, _permit) = self.parked.remove(position).expect("located parked item");
            let outcome = if (item.cancel)() {
                CancelOutcome::Requested
            } else {
                CancelOutcome::AlreadyTerminal
            };
            return Ok(CancellationStart::Answered(outcome));
        }
        let Some(decision) = self.reservations.request_cancellation(command_id) else {
            return Ok(CancellationStart::Answered(CancelOutcome::NotInFlight));
        };
        match decision {
            CancellationDecision::Accepted(receiver)
            | CancellationDecision::AlreadyRequested(receiver) => {
                if self
                    .reservations
                    .try_claim_cancellation_dispatch(command_id)
                {
                    self.dispatch_native_cancellation(command_id);
                }
                Ok(CancellationStart::Pending(receiver))
            }
            CancellationDecision::AlreadyCompleted => {
                Ok(CancellationStart::Answered(CancelOutcome::AlreadyTerminal))
            }
            CancellationDecision::NotCancellable => {
                Ok(CancellationStart::Answered(CancelOutcome::NotCancellable))
            }
        }
    }

    fn dispatch_native_cancellation(&mut self, command_id: CommandId) {
        let gate = match self.lifecycle.gate_for_dispatch() {
            Ok(gate) => gate,
            Err(error) => {
                let faulted = !matches!(error, WaiterError::Closed);
                self.handle_cancellation_result(command_id, Err(error));
                if faulted {
                    self.lifecycle.fault();
                }
                return;
            }
        };
        let lifecycle = Arc::clone(&self.lifecycle);
        let inbox_tx = self.inbox_tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = match catch_unwind(AssertUnwindSafe(|| gate.cancel_operation(command_id)))
            {
                Ok(result) => result.map_err(WaiterError::DispatchRejected),
                Err(_) => {
                    lifecycle.fault();
                    Err(WaiterError::TransportFault)
                }
            };
            if inbox_tx
                .send(InboxItem::Internal(
                    InternalCompletion::CancellationResolved(CancellationResolved {
                        id: command_id,
                        result,
                    }),
                ))
                .is_err()
                && lifecycle.is_open()
            {
                lifecycle.fault();
            }
        });
    }

    pub(super) fn handle_cancellation_result(
        &mut self,
        command_id: CommandId,
        result: Result<CancelOutcome, WaiterError>,
    ) {
        let requested = matches!(result, Ok(CancelOutcome::Requested));
        let public_events = self
            .reservations
            .resolve_cancellation_and_release_public_events(command_id, result);
        if let Some(completion) = self.reservations.command_completion(command_id) {
            if requested {
                completion.confirm_completed();
            }
            completion.resolve_cancellation_outcome(requested);
        }
        for event in public_events {
            if self.publish_event(event).is_err() {
                break;
            }
        }
        if requested {
            self.waiters.cancel(command_id);
        } else {
            self.reservations.try_clear_cancellation(command_id);
            self.settle_waiter_if_ready(command_id);
        }
        self.advance_and_retire_reservations();
    }

    pub(super) fn handle_ingress_event(&mut self, event: BleEvent) {
        if !self.lifecycle.is_open() {
            return;
        }
        // A mismatched pair must not become evidence against a pending dispatch.
        if self.reservations.is_foreign_disconnect(&event)
            || self.reservations.is_foreign_connected(&event)
        {
            return;
        }
        match self.reservations.gate_event(event) {
            Ok(Some(event)) => self.process_event(event),
            Ok(None) => {}
            Err(ReconciliationFault::NotificationOverflow {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
            }) => {
                self.observations.fail_notification_overflow(
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    characteristic_id,
                );
            }
            Err(fault) => {
                tracing::error!(
                    ?fault,
                    "BLE event failed dispatch evidence reconciliation; closing runtime"
                );
                self.lifecycle.fault();
            }
        }
    }

    pub(super) fn handle_dispatch_result(
        &mut self,
        command_id: CommandId,
        result: Result<(), CommandDispatchError>,
    ) {
        let completion = self.reservations.command_completion(command_id);
        let cancellation_requested =
            result.is_err() && self.reservations.is_cancellation_requested(command_id);
        if cancellation_requested {
            // Dispatch was rejected before native cancellation could run; the operation is already
            // terminal with the dispatch error, never `CancelOutcome::Requested`.
            self.handle_cancellation_result(command_id, Ok(CancelOutcome::AlreadyTerminal));
        }
        if result.is_err()
            && let Some(connection_id) = self.reservations.disconnect_connection(command_id)
        {
            self.observations
                .clear_operator_disconnect(connection_id, None);
        }
        let resolution = self.reservations.resolve_dispatch(command_id, &result);
        if result.is_ok()
            && self
                .reservations
                .try_claim_cancellation_dispatch(command_id)
        {
            self.dispatch_native_cancellation(command_id);
        }
        match resolution.action {
            DispatchAction::NoAction => {}
            DispatchAction::StartCleanup => self.lifecycle.start_cleanup(),
            DispatchAction::FaultRuntime(fault) => {
                tracing::error!(
                    ?fault,
                    command_id = command_id.value,
                    "BLE dispatch result contradicted reserved event evidence; closing runtime"
                );
                self.lifecycle.fault();
            }
        }
        if let Err(error) = result {
            if let Some(completion) = completion {
                completion.record_outcome(false, false);
            }
            self.waiters
                .finish(command_id, Err(WaiterError::DispatchRejected(error)));
        }
        for event in resolution.events_to_replay {
            if !self.lifecycle.is_open() {
                break;
            }
            self.process_event(event);
        }
        self.advance_and_retire_reservations();
    }

    fn process_event(&mut self, event: BleEvent) {
        // Recheck ownership on replay before entering a cancellation FIFO.
        if self.reservations.is_foreign_disconnect(&event)
            || self.reservations.is_foreign_connected(&event)
        {
            return;
        }
        let event = match self.reservations.decide_publication(&event) {
            Ok(PublicationDecision::Publish) => match self.publish_event(event) {
                Ok(Some(evidence)) => evidence,
                Ok(None) | Err(_) => return,
            },
            Ok(PublicationDecision::Defer | PublicationDecision::Suppress) => event,
            Ok(PublicationDecision::OverflowNotification {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
            }) => {
                self.observations.fail_notification_overflow(
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    characteristic_id,
                );
                return;
            }
            Err(fault) => {
                tracing::error!(
                    ?fault,
                    "BLE public evidence overflowed pending cancellation; closing runtime"
                );
                self.lifecycle.fault();
                return;
            }
        };
        if !self.lifecycle.is_open() {
            return;
        }
        if let Err(fault) = self.reservations.record_event_evidence(&event) {
            tracing::error!(
                ?fault,
                "BLE event evidence conflicted with reserved state; closing runtime"
            );
            self.lifecycle.fault();
            return;
        }
        if !self.lifecycle.is_open() {
            return;
        }
        self.settle_event_waiters(&event);
        self.advance_and_retire_reservations();
    }

    fn settle_event_waiters(&mut self, event: &BleEvent) {
        if let BleEvent::ConnectionStateChanged {
            command_id,
            connection_id,
            result,
        } = event
        {
            let disconnect_failed = matches!(result, bleng_core::ConnectionStateResult::Err { .. })
                && command_id.is_some_and(|cmd| {
                    self.reservations
                        .matches_disconnect_command(*connection_id, cmd)
                });
            if is_connection_lost(event, *connection_id) || disconnect_failed {
                let command_ids = self.reservations.accepted_command_ids(*connection_id);
                for command_id in &command_ids {
                    if self
                        .reservations
                        .survives_disconnect(*connection_id, *command_id)
                    {
                        continue;
                    }
                    if let Some(completion) = self.reservations.command_completion(*command_id)
                        && !completion.is_completed()
                    {
                        // Confirm completion for cancel() accounting without stamping StartFailed:
                        // the `ConnectionStateChanged` link-loss event itself delivers
                        // `ConnectionClosed` / `ConnectionLost` to coupled observation lanes once
                        // published, even if temporarily deferred behind a sibling cancellation.
                        completion.confirm_completed();
                    }
                }
                self.waiters.disconnect_commands(command_ids);
            }
            if let Some(command_id) = self.reservations.disconnect_command(*connection_id) {
                self.settle_waiter_if_ready(command_id);
            }
        }
        if let Some(command_id) = event.command_id() {
            self.settle_waiter_if_ready(command_id);
        }
        if matches!(event, BleEvent::ScanStopped { .. })
            && let Some(command_id) = self.reservations.stop_command()
        {
            self.settle_waiter_if_ready(command_id);
        }
    }

    fn advance_and_retire_reservations(&mut self) {
        match self.reservations.advance_and_retire() {
            Ok(failed_disconnects) => {
                for (connection_id, command_id) in failed_disconnects {
                    self.observations
                        .clear_operator_disconnect(connection_id, Some(command_id));
                }
            }
            Err(_) => self.lifecycle.fault(),
        }
    }

    /// A scan advertisement has a single destination and no command evidence.
    /// Control events remain available to the actor after observation delivery.
    fn publish_event(&self, event: BleEvent) -> Result<Option<BleEvent>, WaiterError> {
        self.require_open()?;
        Ok(self.observations.publish(event))
    }

    fn settle_waiter_if_ready(&mut self, command_id: CommandId) {
        let has_waiter = self.waiters.contains(command_id);
        let cancellation_requested = self.reservations.is_cancellation_requested(command_id);
        if !cancellation_requested && self.waiters.try_finish_deferred(command_id) {
            return;
        }
        let completion = self
            .reservations
            .command_completion(command_id)
            .or_else(|| self.reservations.completion_observer(command_id));
        if !has_waiter
            && completion
                .as_ref()
                .is_none_or(|observer| observer.is_completed())
        {
            return;
        }
        if let Some(result) = self.reservations.waiter_result(command_id) {
            if let Some(completion) = completion {
                completion.confirm_completed();
                completion.record_outcome(result.is_ok(), cancellation_requested);
            }
            if has_waiter {
                if cancellation_requested {
                    self.waiters.defer_result(command_id, result);
                } else {
                    self.waiters.finish(command_id, result);
                }
            }
        }
    }
}

impl Drop for BlengActor {
    fn drop(&mut self) {
        if self.lifecycle.is_open() {
            self.lifecycle.fault();
        }
        let reason = if self.lifecycle.phase() == RuntimePhase::Faulted {
            WaiterCloseReason::TransportFault
        } else {
            WaiterCloseReason::Closed
        };
        self.waiters.close(reason);
    }
}
