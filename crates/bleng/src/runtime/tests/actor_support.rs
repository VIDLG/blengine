use crate::{
    runtime::{
        BlengActor, CommandRoute, IdGenerator, IngressPermits, RuntimePhase, TopLevelKind,
        actor::ActorHandle,
        messages::{InboxItem, OperationSpec},
        reservations::GattAccess,
        shared::OperationSubmission,
    },
    waiter::{WaiterError, WaiterOutcome, WaiterSuccess},
};
use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleEvent, CommandId, ConnectionId,
    DiscoverGattCommand, GattDatabase, GattSessionId, InitializeCommand, NotificationModeRequest,
    PeripheralId, SubscriptionId,
};
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::sync::{Notify, Semaphore, mpsc as tokio_mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub(crate) type TestActorFn = Box<
    dyn for<'a> FnOnce(
            &'a mut BlengActor,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>
        + Send,
>;

impl ActorHandle {
    pub(crate) async fn ask_test<R: Send + 'static>(
        &self,
        f: impl for<'a> FnOnce(
            &'a mut BlengActor,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send + 'a>>
        + Send
        + 'static,
    ) -> Result<R, WaiterError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let wrapper: TestActorFn = Box::new(move |actor| {
            Box::pin(async move {
                let res = f(actor).await;
                let _ = reply_tx.send(res);
            })
        });
        if self.inbox_tx.send(InboxItem::Test(wrapper)).is_err() {
            return Err(WaiterError::TransportFault);
        }
        reply_rx.await.map_err(|_| WaiterError::TransportFault)
    }

    pub(crate) fn try_send_test_fn(
        &self,
        f: impl for<'a> FnOnce(
            &'a mut BlengActor,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>
        + Send
        + 'static,
    ) -> Result<(), Box<tokio_mpsc::error::SendError<InboxItem>>> {
        self.inbox_tx
            .send(InboxItem::Test(Box::new(f)))
            .map_err(Box::new)
    }

    pub(crate) fn test_dummy() -> Self {
        let (inbox_tx, _) = tokio_mpsc::unbounded_channel();
        Self {
            inbox_tx,
            cmd_permits: Arc::new(Semaphore::new(1)),
            cancel_permits: Arc::new(Semaphore::new(1)),
            ingress_permits: IngressPermits::new(1, 1),
            shutdown_token: CancellationToken::new(),
        }
    }
}

type WaiterReceiver = oneshot::Receiver<WaiterOutcome>;

impl BlengActor {
    /// Count every issued ID, including old cycles, so an orphan cannot hide behind a fresh link.
    pub(crate) fn live_commands_through(&self, last: CommandId) -> [usize; 3] {
        let mut counts = [0; 3];
        for id in (1..=last.value).map(CommandId::from) {
            counts[0] += usize::from(self.waiters.contains(id));
            counts[1] += usize::from(self.reservations.command_completion(id).is_some());
            counts[2] += usize::from(self.reservations.completion_observer(id).is_some());
        }
        counts
    }

    pub(super) fn register_waiter(
        &mut self,
        route: CommandRoute,
    ) -> Result<(CommandId, WaiterReceiver), WaiterError> {
        let fails_on_disconnect = matches!(route, CommandRoute::Connection { .. });
        self.register_waiter_with_disconnect(route, fails_on_disconnect)
    }

    pub(super) fn register_disconnect_waiter_for_test(
        &mut self,
        connection_id: ConnectionId,
    ) -> Result<(CommandId, WaiterReceiver), WaiterError> {
        self.register_waiter_with_disconnect(CommandRoute::Connection { connection_id }, false)
    }

    fn register_waiter_with_disconnect(
        &mut self,
        route: CommandRoute,
        fails_on_disconnect: bool,
    ) -> Result<(CommandId, WaiterReceiver), WaiterError> {
        let id = self.observations.allocate_test_command_id()?;
        let result_rx = self.waiters.register(id, fails_on_disconnect)?;
        self.reservations.register_command(id, route);
        Ok((id, result_rx))
    }

    pub(crate) fn assume_initialized_for_test(&mut self) {
        let command_id = CommandId::from(0);
        self.reservations
            .test_initialization()
            .reserve_initialize(command_id);
        self.reservations
            .test_initialization()
            .resolve_dispatch(command_id, &Ok(()))
            .unwrap();
        self.reservations
            .test_initialization()
            .record_event(&BleEvent::AdapterSnapshotChanged {
                command_id: Some(command_id),
                snapshot: AdapterSnapshot {
                    state: AdapterState::PoweredOn,
                    scan_authorization: AuthorizationState::Authorized,
                    connection_authorization: AuthorizationState::Authorized,
                    name: None,
                },
            });
        self.reservations
            .test_initialization()
            .progress_mut(command_id)
            .expect("reserved initialization")
            .record_terminal(&Ok(()));
        self.reservations
            .test_initialization()
            .advance_after_settlement()
            .unwrap();
        self.reservations
            .test_initialization()
            .require_initialized()
            .unwrap();
    }

    pub(crate) fn register_waiter_for_test(
        &mut self,
        command_ids: &IdGenerator,
        id: CommandId,
        route: CommandRoute,
    ) -> Result<oneshot::Receiver<WaiterOutcome>, WaiterError> {
        match self.lifecycle.phase() {
            RuntimePhase::Closed => return Err(WaiterError::Closed),
            RuntimePhase::Faulted => return Err(WaiterError::TransportFault),
            _ => {}
        }
        let allocated: CommandId = command_ids.allocate()?.into();
        let fails_on_disconnect = matches!(route, CommandRoute::Connection { .. });
        let result_rx = self.waiters.register(allocated, fails_on_disconnect)?;
        self.reservations.register_command(allocated, route);
        assert_eq!(allocated, id, "fixture command IDs must be sequential");
        Ok(result_rx)
    }

    pub(crate) fn check_consumed_ids_for_test(
        &mut self,
        command_ids: &IdGenerator,
    ) -> Result<(), WaiterError> {
        let adapter_route = CommandRoute::TopLevel(TopLevelKind::DevicesQuery);
        let register = |actor: &mut Self| -> Result<(CommandId, WaiterReceiver), WaiterError> {
            let id: CommandId = command_ids.allocate()?.into();
            let rx = actor.waiters.register(id, false)?;
            actor.reservations.register_command(id, adapter_route);
            Ok((id, rx))
        };
        let mut receivers = Vec::new();
        for expected in 1..=64 {
            assert_eq!(self.allocate_resource_id()?, expected);
            let (command, receiver) = register(self)?;
            assert_eq!(command, CommandId { value: expected });
            receivers.push(receiver);
        }

        assert_eq!(self.allocate_resource_id()?, 65);
        assert!(matches!(register(self), Err(WaiterError::CapacityExceeded)));
        self.waiters.cancel(1.into());
        assert_eq!(receivers[0].try_recv(), Ok(Err(WaiterError::Cancelled)));

        assert_eq!(self.allocate_resource_id()?, 66);
        let (command, mut receiver) = register(self)?;
        assert_eq!(
            command,
            66.into(),
            "failed registration must consume its command ID"
        );
        self.waiters.cancel(command);
        assert_eq!(receiver.try_recv(), Ok(Err(WaiterError::Cancelled)));

        let (next_command, _receiver) = register(self)?;
        assert_eq!(next_command, 67.into(), "cancellation must not reuse an ID");
        assert_eq!(self.allocate_resource_id()?, 67);
        assert_eq!(self.allocate_resource_id()?, 68);
        self.waiters.cancel(next_command);
        let (next_command, _receiver) = register(self)?;
        assert_eq!(
            next_command,
            68.into(),
            "resource allocation must not advance commands"
        );
        Ok(())
    }
}

pub struct HoldActor {
    pub entered: Arc<Notify>,
    pub release: Arc<Notify>,
}

impl HoldActor {
    pub(crate) fn send_to(self, actor: &super::ActorHandle) {
        actor
            .try_send_test_fn(move |_| {
                Box::pin(async move {
                    self.entered.notify_one();
                    self.release.notified().await;
                })
            })
            .unwrap();
    }
}

pub struct BeginInitializeWithBlockedReservation {
    pub submission: OperationSubmission,
    pub entered_tx: oneshot::Sender<()>,
    pub release_rx: mpsc::Receiver<()>,
}

impl OperationSpec for BeginInitializeWithBlockedReservation {
    type Resource = ();
    type Output = ();
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(_: (), _: (), _: WaiterSuccess) -> Option<()> {
        panic!("cancelled initialization must not reach success decoding")
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        let submission = self.submission.clone();
        let entered_tx = self.entered_tx;
        let release_rx = self.release_rx;
        let result = (|| {
            actor.require_open()?;
            if actor
                .reservations
                .test_initialization()
                .require_not_started()
                .is_err()
            {
                return Err(WaiterError::OperationBusy);
            }
            let command_id =
                actor.register_operation_waiter(&self.submission, CommandRoute::Initialization)?;
            actor.launch_dispatch(
                &self.submission,
                command_id,
                move |reservations| {
                    reservations
                        .test_initialization()
                        .reserve_initialize(command_id);
                    entered_tx
                        .send(())
                        .expect("begin caller dropped before reservation");
                    release_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("reservation gate was not released");
                },
                move |gate| gate.dispatch(InitializeCommand { command_id }),
            )?;
            Ok(())
        })();
        submission.resolve(result);
    }
}

pub struct CancelledRediscovery {
    pub submission: OperationSubmission,
    pub gate: HoldActor,
    pub database: GattDatabase,
    pub checked_tx: oneshot::Sender<(CommandId, GattSessionId)>,
}

impl OperationSpec for CancelledRediscovery {
    type Resource = ();
    type Output = ();
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.database.connection_id)
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(_: (), _: (), _: WaiterSuccess) -> Option<()> {
        panic!("cancelled rediscovery must not reach success decoding")
    }

    fn handle_begin(self, _actor: &mut BlengActor) {
        panic!("CancelledRediscovery must be run via async test hook")
    }
}

impl CancelledRediscovery {
    pub(crate) async fn handle_async(self, actor: &mut BlengActor) {
        let submission = self.submission.clone();
        let result = async {
            self.gate.entered.notify_one();
            self.gate.release.notified().await;
            let connection_id = self.database.connection_id;
            let key = actor
                .reservations
                .test_connections()
                .validate_gatt_discovery(connection_id)?;
            let session_id = actor.allocate_resource_id()?.into();
            let command_id = actor.register_operation_waiter(
                &self.submission,
                CommandRoute::Connection { connection_id },
            )?;
            let mut reserved = false;
            assert_eq!(
                actor.launch_dispatch(
                    &self.submission,
                    command_id,
                    |reservations| {
                        reserved = true;
                        reservations
                            .test_connections()
                            .reserve_gatt_discovery(key, command_id, session_id, None);
                    },
                    move |gate| {
                        gate.dispatch(DiscoverGattCommand {
                            command_id,
                            connection_id,
                            gatt_session_id: session_id,
                        })
                    },
                ),
                Err(WaiterError::Cancelled)
            );
            assert!(
                !reserved,
                "cancelled rediscovery must never install a draft"
            );
            assert!(!actor.waiters.contains(command_id));
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_gatt_discovery(connection_id),
                Ok(key)
            );
            let characteristic_id = self.database.services[0].characteristics[0].id;
            assert_eq!(
                actor.reservations.test_connections().validate_gatt_access(
                    connection_id,
                    self.database.gatt_session_id,
                    characteristic_id,
                    GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive),
                ),
                Ok(key),
                "the committed session remains readable without a pending discovery"
            );
            assert_eq!(
                actor.reservations.test_connections().validate_gatt_access(
                    connection_id,
                    session_id,
                    characteristic_id,
                    GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive)
                ),
                Err(WaiterError::GattNotReady),
                "the cancelled draft session must not become usable"
            );
            let resolution = actor.reservations.resolve_dispatch(command_id, &Ok(()));
            assert!(resolution.events_to_replay.is_empty());
            assert!(matches!(
                resolution.action,
                crate::runtime::reservations::DispatchAction::NoAction
            ));
            self.checked_tx.send((command_id, session_id)).unwrap();
            Err(WaiterError::Cancelled)
        }
        .await;
        submission.resolve(result);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelledLeafKind {
    Rssi,
    Read,
    Write,
    Disconnect,
    EnableNotifications,
    DisableNotifications,
}

pub struct CancelledConnectionLeaf {
    pub submission: OperationSubmission,
    pub sibling_id: CommandId,
    pub gate: HoldActor,
    pub peripheral_id: PeripheralId,
    pub database: GattDatabase,
    pub active_subscription: SubscriptionId,
    pub leaf: CancelledLeafKind,
    pub checked_tx: oneshot::Sender<()>,
}

impl OperationSpec for CancelledConnectionLeaf {
    type Resource = ();
    type Output = ();
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.database.connection_id)
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(_: (), _: (), _: WaiterSuccess) -> Option<()> {
        panic!("cancelled connection leaf must not reach success decoding")
    }

    fn handle_begin(self, _actor: &mut BlengActor) {
        panic!("CancelledConnectionLeaf must be run via async test hook")
    }
}

impl CancelledConnectionLeaf {
    pub(crate) async fn handle_async(self, actor: &mut BlengActor) {
        let submission = self.submission.clone();
        let result = async {
            let key = self.peripheral_id;
            let connection_id = self.database.connection_id;
            let session_id = self.database.gatt_session_id;
            let characteristic_id = self.database.services[0].characteristics[0].id;
            let provisional_subscription = 100.into();
            let leaf = self.leaf;
            let cancelling_rssi = leaf == CancelledLeafKind::Rssi;
            let sibling_id = self.sibling_id;
            let mut sibling_rx = actor.waiters.register(sibling_id, true)?;
            actor
                .reservations
                .register_command(sibling_id, CommandRoute::Connection { connection_id });
            if cancelling_rssi {
                actor.reservations.test_connections().reserve_read(
                    key,
                    sibling_id,
                    session_id,
                    characteristic_id,
                );
            } else {
                actor
                    .reservations
                    .test_connections()
                    .reserve_rssi(key, sibling_id);
            }
            self.gate.entered.notify_one();
            self.gate.release.notified().await;
            let command_id = if leaf == CancelledLeafKind::Disconnect {
                actor.register_disconnect_waiter(&self.submission, connection_id)?
            } else {
                actor.register_operation_waiter(
                    &self.submission,
                    CommandRoute::Connection { connection_id },
                )?
            };
            let mut reserved = false;
            assert_eq!(
                actor.launch_dispatch(
                    &self.submission,
                    command_id,
                    |reservations| {
                        reserved = true;
                        match leaf {
                            CancelledLeafKind::Rssi => reservations
                                .test_connections()
                                .reserve_rssi(key, command_id),
                            CancelledLeafKind::Read => reservations
                                .test_connections()
                                .reserve_read(key, command_id, session_id, characteristic_id),
                            CancelledLeafKind::Write => reservations
                                .test_connections()
                                .reserve_write(key, command_id, session_id, characteristic_id),
                            CancelledLeafKind::Disconnect => {
                                reservations
                                    .test_connections()
                                    .reserve_disconnect(key, command_id);
                            }
                            CancelledLeafKind::EnableNotifications => {
                                reservations.test_connections().reserve_notification_enable(
                                    key,
                                    command_id,
                                    provisional_subscription,
                                    session_id,
                                    characteristic_id,
                                    NotificationModeRequest::PlatformDefault,
                                )
                            }
                            CancelledLeafKind::DisableNotifications => reservations
                                .test_connections()
                                .reserve_notification_disable(
                                    key,
                                    command_id,
                                    self.active_subscription,
                                ),
                        }
                    },
                    move |_| panic!("cancelled {leaf:?} must never dispatch"),
                ),
                Err(WaiterError::Cancelled)
            );
            assert!(!reserved, "{leaf:?} must skip its reserve closure");
            assert!(
                !actor.waiters.contains(command_id),
                "cancelled waiter must be retired"
            );
            assert!(matches!(
                sibling_rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            assert_eq!(
                actor.reservations.waiter_result(1.into()),
                Some(Ok(WaiterSuccess::Connected(connection_id)))
            );
            let unresolved = actor.reservations.resolve_dispatch(command_id, &Ok(()));
            assert!(unresolved.events_to_replay.is_empty());
            assert!(matches!(
                unresolved.action,
                crate::runtime::reservations::DispatchAction::NoAction
            ));
            let (callback, expected) = if cancelling_rssi {
                let value = vec![0x56, 0x78];
                (
                    BleEvent::CharacteristicRead {
                        command_id: sibling_id,
                        connection_id,
                        gatt_session_id: session_id,
                        characteristic_id,
                        value: value.clone(),
                    },
                    WaiterSuccess::CharacteristicRead {
                        connection_id,
                        gatt_session_id: session_id,
                        characteristic_id,
                        value,
                    },
                )
            } else {
                (
                    BleEvent::RssiRead {
                        command_id: sibling_id,
                        connection_id,
                        rssi: -42,
                    },
                    WaiterSuccess::RssiRead(connection_id, -42),
                )
            };
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .gate_event(callback.clone())
                    .unwrap(),
                None
            );
            assert_eq!(actor.reservations.waiter_result(sibling_id), None);
            let resolution = actor.reservations.resolve_dispatch(sibling_id, &Ok(()));
            assert!(matches!(
                resolution.action,
                crate::runtime::reservations::DispatchAction::NoAction
            ));
            assert_eq!(resolution.events_to_replay, vec![callback]);
            for event in &resolution.events_to_replay {
                actor.reservations.record_event_evidence(event).unwrap();
            }
            assert_eq!(actor.reservations.waiter_result(sibling_id), None);
            actor.reservations.record_terminal(sibling_id, None);
            assert_eq!(
                actor.reservations.waiter_result(sibling_id),
                Some(Ok(expected.clone()))
            );
            actor.settle_waiter_if_ready(sibling_id);
            assert_eq!(sibling_rx.try_recv(), Ok(Ok(expected)));
            actor.reservations.test_connections().retire_completed();
            assert_eq!(actor.reservations.waiter_result(sibling_id), None);
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_rssi(connection_id),
                Ok(key)
            );
            assert_eq!(
                actor.reservations.test_connections().validate_gatt_access(
                    connection_id,
                    session_id,
                    characteristic_id,
                    GattAccess::Write
                ),
                Ok(key),
                "the committed database remains usable without a draft or cancelled I/O slot"
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_notification_disable(
                        connection_id,
                        session_id,
                        provisional_subscription
                    ),
                Err(WaiterError::SubscriptionNotActive)
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_notification_disable(
                        connection_id,
                        session_id,
                        self.active_subscription
                    ),
                Ok((key, characteristic_id)),
                "the active route keeps its exact session/characteristic and no disable transition"
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_notification_enable(connection_id, session_id, characteristic_id),
                Err(WaiterError::OperationBusy),
                "the existing route still excludes a duplicate enable"
            );
            assert_eq!(
                actor.reservations.test_connections().validate_gatt_access(
                    connection_id,
                    session_id,
                    characteristic_id,
                    GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive)
                ),
                Err(WaiterError::OperationBusy),
                "the active route still excludes reads of its characteristic"
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_gatt_discovery(connection_id),
                Err(WaiterError::GattBusy)
            );
            self.checked_tx.send(()).unwrap();
            Err(WaiterError::Cancelled)
        }
        .await;
        submission.resolve(result);
    }
}

pub struct BeginInitializeAfterCleanup {
    pub submission: OperationSubmission,
    pub phase: RuntimePhase,
    pub expected_error: WaiterError,
}

impl OperationSpec for BeginInitializeAfterCleanup {
    type Resource = ();
    type Output = ();
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(_: (), _: (), _: WaiterSuccess) -> Option<()> {
        panic!("cleanup before launch must not reach success decoding")
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        let submission = self.submission.clone();
        let result = (|| {
            actor.require_open()?;
            actor
                .reservations
                .test_initialization()
                .require_not_started()?;
            let command_id =
                actor.register_operation_waiter(&self.submission, CommandRoute::Initialization)?;
            match self.phase {
                RuntimePhase::Open => actor.lifecycle.start_cleanup(),
                RuntimePhase::Closed => {
                    actor.lifecycle.mark_closed();
                    actor.lifecycle.start_cleanup();
                }
                RuntimePhase::Faulted => actor.lifecycle.fault(),
            }
            let error = actor
                .launch_dispatch(
                    &self.submission,
                    command_id,
                    |_| panic!("cleanup before launch must not reserve initialization"),
                    |_| panic!("cleanup before launch must not dispatch a backend command"),
                )
                .expect_err("cleanup before launch must reject dispatch");
            assert_eq!(error, self.expected_error);
            assert!(!actor.waiters.contains(command_id));
            assert_eq!(
                actor
                    .reservations
                    .test_initialization()
                    .require_not_started(),
                Ok(())
            );
            assert_eq!(actor.lifecycle.phase(), self.phase);
            Err(error)
        })();
        submission.resolve(result);
    }
}
