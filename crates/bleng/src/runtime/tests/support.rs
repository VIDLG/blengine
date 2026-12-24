//! Owner-local fixtures and shared scenario data. These helpers are compiled
//! only inside owner tests; they do not add production methods or field access.

use crate::runtime::{
    BlengActor, OperationHandoff, ResultSlot,
    messages::{
        BeginConnect, BeginDisableNotifications, BeginDisconnect, BeginDiscoverGatt,
        BeginEnableNotifications, BeginInitialize, BeginRead, BeginRssi, BeginScan, BeginStop,
        BeginWrite, DispatchResolved, InboxItem, InternalCompletion, OperationSpec,
    },
    operation::OperationTicket,
    shared::OperationSubmission,
};
use crate::runtime::{RuntimePhase, owner::WaiterTicket};
use crate::waiter::WaiterSender;
use tokio::time::Instant;

pub(super) use crate::runtime::actor::HoldActor;

pub(super) use crate::runtime::{CommandRoute, RuntimeOwner, TopLevelKind};
pub(super) use crate::{
    BlengError, NotificationSubscription,
    cleanup::AssemblyAdmissionError,
    waiter::{WaiterError, WaiterSuccess},
};
pub(super) use bleng_core::{
    AdapterSnapshot, AdapterState, AdvertisementObservation, AuthorizationState,
    BackendCapabilities, BackendError, BackendEventIngressHandle, BackendGate, BleBackend,
    BleErrorCategory, BleEvent, BleEventError, BleEventSink, BluetoothUuid, CancelOperationRequest,
    CancelOutcome, CharacteristicProperties, CommandDispatchError, CommandId, ConnectCommand,
    ConnectionId, ConnectionState, ConnectionStateResult, DisconnectCommand, DiscoverGattCommand,
    EventIngressStatus, GattCharacteristic, GattCharacteristicId, GattDatabase, GattService,
    GattServiceId, GattSessionId, InitializeCommand, NotificationAction, NotificationMode,
    NotificationModeRequest, NotificationState, PeripheralId, ReadCharacteristicCommand,
    ReadRssiCommand, ScanOptions, ScanSessionId, ScanStopReason, ScanStopResult,
    SetNotificationsCommand, StartScanCommand, StopScanCommand, SubscriptionId,
    WriteCharacteristicCommand, WriteType,
};
pub(super) use bleng_testkit::{
    CancellationPolicy, EventScenario, RecordedCommand, ScenarioBackend,
};
pub(super) use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
pub(super) use tokio::sync::{Notify, oneshot};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EventReadError {
    Timeout,
    Fault,
}

impl From<EventReadError> for BlengError {
    fn from(error: EventReadError) -> Self {
        match error {
            EventReadError::Timeout => Self::Timeout,
            EventReadError::Fault => Self::TransportFault,
        }
    }
}

// The log records backend entry, which can precede the actor's dispatch acknowledgement.
pub(super) async fn wait_for_dispatch<T: std::fmt::Debug>(
    handle: &bleng_testkit::ScenarioBackendHandle,
    count: usize,
    pending: impl Future<Output = T>,
) {
    tokio::select! {
        biased;
        result = pending => panic!("operation completed before callbacks at dispatch {count}: {result:?}"),
        seen = tokio::time::timeout(Duration::from_secs(2), async {
            while handle.commands().len() < count {
                tokio::task::yield_now().await;
            }
        }) => seen.unwrap_or_else(|_| panic!("missing dispatch {count}: {:?}", handle.commands())),
    }
    assert_eq!(handle.commands().len(), count);
}

impl RuntimeOwner {
    pub(crate) async fn live_commands_through(&self, last: CommandId) -> [usize; 3] {
        self.actor
            .ask_test(move |actor| Box::pin(async move { actor.live_commands_through(last) }))
            .await
            .expect("actor alive at resource checkpoint")
    }

    pub(crate) async fn next_event(
        &self,
        timeout: Duration,
    ) -> Result<Option<BleEvent>, EventReadError> {
        tokio::time::timeout(timeout, async {
            let mut public_event_rx = self.observations.test_event_rx().lock().await;
            let public_event_rx = public_event_rx
                .as_mut()
                .expect("test event tap receiver present");
            let mut phase_rx = self.lifecycle.subscribe_phase();
            loop {
                match self.lifecycle.phase() {
                    RuntimePhase::Faulted => return Err(EventReadError::Fault),
                    RuntimePhase::Closed => return Ok(None),
                    RuntimePhase::Open => {}
                }
                tokio::select! {
                    event = public_event_rx.recv() => {
                        match self.lifecycle.phase() {
                            RuntimePhase::Faulted => return Err(EventReadError::Fault),
                            RuntimePhase::Closed => return Ok(None),
                            RuntimePhase::Open => {}
                        }
                        return Ok(event);
                    }
                    _ = phase_rx.changed() => {}
                }
            }
        })
        .await
        .map_err(|_| EventReadError::Timeout)?
    }

    pub(super) async fn wait_for_event(&self, expected: BleEvent) {
        let bound = Duration::from_secs(2);
        tokio::time::timeout(bound, async {
            while self
                .next_event(bound)
                .await
                .unwrap()
                .expect("event stream closed")
                != expected
            {}
        })
        .await
        .unwrap_or_else(|_| panic!("missing event: {expected:?}"));
    }

    pub(super) async fn assert_pending<T: std::fmt::Debug>(
        &self,
        mut operation: std::pin::Pin<&mut impl Future<Output = T>>,
        reason: &str,
    ) {
        use std::task::{Context, Poll, Waker};

        // Submit lazy operations before the FIFO barrier. Publication can precede waiter settlement.
        let mut check = || {
            if let Poll::Ready(outcome) = operation
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            {
                panic!("{reason}: {outcome:?}");
            }
        };
        check();
        self.hold_actor_for_test().await.notify_one();
        check();
    }

    pub(crate) fn fault_read_runtime_for_test(&self) {
        self.lifecycle.fault();
    }

    pub(crate) async fn read_settlement_barrier(&self, slot: ResultSlot<Vec<u8>>, completed: bool) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let s = slot.clone();
                if self
                    .actor
                    .ask_test(move |_| Box::pin(async move { s.completion_probe().is_completed() }))
                    .await
                    .unwrap()
                    == completed
                {
                    break;
                }
            }
        })
        .await
        .expect("actor did not reach the expected read settlement");
    }

    pub(super) fn begin_operation<M: OperationSpec>(
        &self,
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
    ) -> Result<OperationHandoff<M::Output>, WaiterError> {
        self.submit_operation(None, make_message)
    }

    pub(super) fn begin_async_operation<M: OperationSpec>(
        &self,
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
        run_async: impl for<'a> FnOnce(
            M,
            &'a mut BlengActor,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = ()> + Send + 'a>,
        > + Send
        + 'static,
    ) -> Result<OperationHandoff<M::Output>, WaiterError> {
        self.lifecycle.require_submission_ready()?;
        let id = self.command_ids.allocate()?.into();
        let (sender, receiver) = WaiterSender::new();
        let submission = OperationSubmission::new(id, sender, M::is_cancellable());
        let message = make_message(submission.clone());
        let correlation = message.correlation();
        if self
            .actor
            .try_send_test_fn(move |actor| run_async(message, actor))
            .is_err()
        {
            self.lifecycle.require_open()?;
            self.lifecycle.fault();
            return Err(WaiterError::TransportFault);
        }
        let waiter = WaiterTicket::new(
            id,
            receiver,
            self.actor.clone(),
            Arc::clone(&self.lifecycle),
        );
        Ok(OperationTicket::from_spec::<M>(waiter, submission, correlation).into_handoff())
    }

    pub(super) async fn run_operation<M: OperationSpec>(
        &self,
        timeout: Duration,
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
    ) -> Result<M::Output, WaiterError> {
        let deadline = Instant::now() + timeout;
        let pending = self.begin_operation(make_message)?;
        pending.result_slot().wait_until(deadline).await
    }

    pub(super) async fn run_async_operation<M: OperationSpec>(
        &self,
        timeout: Duration,
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
        run_async: impl for<'a> FnOnce(
            M,
            &'a mut BlengActor,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = ()> + Send + 'a>,
        > + Send
        + 'static,
    ) -> Result<M::Output, WaiterError> {
        let deadline = Instant::now() + timeout;
        let pending = self.begin_async_operation(make_message, run_async)?;
        pending.result_slot().wait_until(deadline).await
    }

    pub(super) async fn initialize(
        &self,
        timeout: Duration,
    ) -> Result<AdapterSnapshot, WaiterError> {
        self.run_operation(timeout, |submission| BeginInitialize { submission })
            .await
    }

    pub(super) async fn start_scan(
        &self,
        options: ScanOptions,
        timeout: Duration,
    ) -> Result<ScanSessionId, WaiterError> {
        self.run_operation(timeout, |submission| BeginScan {
            submission,
            options,
        })
        .await
    }

    pub(super) async fn connect(
        &self,
        peripheral_id: PeripheralId,
        timeout: Duration,
    ) -> Result<ConnectionId, WaiterError> {
        self.run_operation(timeout, |submission| BeginConnect {
            auto_connect: false,
            submission,
            peripheral_id,
        })
        .await
    }

    pub(super) async fn disconnect(
        &self,
        connection: ConnectionId,
        timeout: Duration,
    ) -> Result<(), WaiterError> {
        self.run_operation(timeout, |submission| BeginDisconnect {
            submission,
            connection,
        })
        .await
    }

    pub(super) async fn discover_gatt(
        &self,
        connection: ConnectionId,
        timeout: Duration,
    ) -> Result<GattDatabase, WaiterError> {
        self.run_operation(timeout, |submission| BeginDiscoverGatt {
            submission,
            connection,
            validity: None,
        })
        .await
    }

    pub(super) async fn read_rssi(
        &self,
        connection: ConnectionId,
        timeout: Duration,
    ) -> Result<i16, WaiterError> {
        self.run_operation(timeout, |submission| BeginRssi {
            submission,
            connection,
        })
        .await
    }

    pub(super) async fn read_characteristic(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        timeout: Duration,
    ) -> Result<Vec<u8>, WaiterError> {
        self.run_operation(timeout, |submission| BeginRead {
            submission,
            connection,
            session,
            characteristic,
        })
        .await
    }

    pub(super) async fn write_characteristic(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        value: Vec<u8>,
        write_type: WriteType,
        timeout: Duration,
    ) -> Result<(), WaiterError> {
        self.run_operation(timeout, |submission| BeginWrite {
            submission,
            connection,
            session,
            characteristic,
            value,
            write_type,
        })
        .await
    }

    pub(super) async fn stop_scan(
        &self,
        session: ScanSessionId,
        timeout: Duration,
    ) -> Result<(), WaiterError> {
        self.run_operation(timeout, |submission| BeginStop {
            submission,
            session,
        })
        .await
    }

    pub(super) async fn enable_notifications(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        mode: NotificationModeRequest,
        timeout: Duration,
    ) -> Result<(SubscriptionId, Option<NotificationMode>), WaiterError> {
        self.run_operation(timeout, |submission| BeginEnableNotifications {
            submission,
            connection,
            session,
            characteristic,
            mode,
        })
        .await
        .map(|sub: NotificationSubscription| (sub.subscription, sub.actual_mode))
    }

    pub(super) async fn disable_notifications(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        subscription: SubscriptionId,
        timeout: Duration,
    ) -> Result<(), WaiterError> {
        self.run_operation(timeout, |submission| BeginDisableNotifications {
            submission,
            connection,
            session,
            subscription,
        })
        .await
    }

    pub(crate) async fn hold_actor_for_test(&self) -> Arc<Notify> {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        HoldActor {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        }
        .send_to(&self.actor);
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("actor did not enter the submission gate");
        release
    }

    pub(super) fn new_assuming_initialized() -> std::io::Result<Self> {
        let owner = Self::new()?;
        owner
            .actor
            .try_send_test_fn(|actor| {
                Box::pin(async move {
                    actor.assume_initialized_for_test();
                })
            })
            .expect("new actor has mailbox capacity");
        Ok(owner)
    }

    pub(super) async fn register_waiter(
        &self,
        id: CommandId,
        route: CommandRoute,
    ) -> Result<WaiterTicket, WaiterError> {
        match self.lifecycle.phase() {
            RuntimePhase::Closed => return Err(WaiterError::Closed),
            RuntimePhase::Faulted => return Err(WaiterError::TransportFault),
            _ => {}
        }
        let command_ids = Arc::clone(&self.command_ids);
        let result_rx = match self
            .actor
            .ask_test(move |actor| {
                Box::pin(async move { actor.register_waiter_for_test(&command_ids, id, route) })
            })
            .await
        {
            Ok(Ok(result_rx)) => result_rx,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                self.lifecycle.fault();
                return Err(match self.lifecycle.phase() {
                    RuntimePhase::Closed => WaiterError::Closed,
                    _ => WaiterError::TransportFault,
                });
            }
        };
        Ok(WaiterTicket::new(
            id,
            result_rx,
            self.actor.clone(),
            Arc::clone(&self.lifecycle),
        ))
    }

    pub(super) fn resolve_dispatch(&self, id: CommandId, result: Result<(), CommandDispatchError>) {
        if self
            .actor
            .inbox_tx
            .send(InboxItem::Internal(InternalCompletion::DispatchResolved(
                DispatchResolved { id, result },
            )))
            .is_err()
            && self.lifecycle.phase() == RuntimePhase::Open
        {
            self.lifecycle.fault();
        }
    }

    pub(super) async fn discover_gatt_session(
        &self,
        connection: ConnectionId,
        deadline: Duration,
    ) -> Result<GattSessionId, WaiterError> {
        self.discover_gatt(connection, deadline)
            .await
            .map(|database| database.gatt_session_id)
    }

    pub(super) fn is_closed(&self) -> bool {
        self.lifecycle.phase() == RuntimePhase::Closed
    }

    pub(super) fn attach_gate(&self, gate: Arc<BackendGate>) -> Result<(), AssemblyAdmissionError> {
        self.lifecycle
            .with_admission(|admission| admission.commit(gate, || self.lifecycle.is_open()))
    }

    pub(super) fn event_sink(&self) -> Arc<dyn BleEventSink> {
        self.backend_port()
    }

    pub(super) fn faulted_for_test(&self) -> bool {
        self.lifecycle.phase() == RuntimePhase::Faulted
    }

    pub(super) async fn wait_for_actor_stop_for_test(&self) {
        self.actor.inbox_tx.closed().await;
    }
}

pub(super) enum BlockedDispatch {
    Rssi,
    NotificationEnable(GattCharacteristicId),
}

pub(super) struct BlockingDispatchBackend {
    pub(super) inner: ScenarioBackend,
    pub(super) blocked: BlockedDispatch,
    pub(super) entered: Arc<Notify>,
    pub(super) release_rx: Arc<Mutex<mpsc::Receiver<()>>>,
    // Selected inner submission returned (Ok or Err), not actor acknowledgement.
    pub(super) finished: Arc<Notify>,
}

impl BlockingDispatchBackend {
    fn wait(&self) {
        self.entered.notify_one();
        self.release_rx
            .lock()
            .unwrap()
            .recv()
            .expect("blocking dispatch release sender dropped");
    }
}

impl BleBackend for BlockingDispatchBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.inner.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.inner.bind_event_ingress(ingress)
    }

    fn dispatch(&self, command: bleng_core::BleCommand) -> Result<(), CommandDispatchError> {
        let should_block = match (&self.blocked, &command) {
            (
                BlockedDispatch::NotificationEnable(characteristic),
                bleng_core::BleCommand::SetNotifications(cmd),
            ) => {
                matches!(cmd.action, NotificationAction::Enable { .. })
                    && *characteristic == cmd.characteristic_id
            }
            (BlockedDispatch::Rssi, bleng_core::BleCommand::ReadRssi(_)) => true,
            _ => false,
        };
        if should_block {
            self.wait();
        }
        let result = self.inner.dispatch(command);
        if should_block {
            self.finished.notify_one();
        }
        result
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.inner.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.inner.dispose()
    }
}

pub(super) fn event() -> BleEvent {
    event_with_message("fixture")
}

pub(super) fn event_with_message(message: &str) -> BleEvent {
    BleEvent::BackendError {
        error: BleEventError {
            category: BleErrorCategory::Internal,
            message: message.to_owned(),
            platform_details: None,
        },
    }
}

pub(super) fn init_command(id: u64) -> RecordedCommand {
    RecordedCommand::Initialize(InitializeCommand {
        command_id: id.into(),
    })
}

pub(super) fn init_snapshot() -> AdapterSnapshot {
    AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("fixture".to_owned()),
    }
}

pub(super) fn init_snapshot_event(command: Option<u64>) -> BleEvent {
    BleEvent::AdapterSnapshotChanged {
        command_id: command.map(Into::into),
        snapshot: init_snapshot(),
    }
}

pub(super) fn connected_event(command: u64, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: Some(command.into()),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    }
}

pub(super) fn connect_scenario(command: u64, connection: u64, peripheral: u64) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: command.into(),
            connection_id: connection.into(),
            peripheral_id: peripheral.into(),
        }),
        vec![
            connected_event(command, connection),
            BleEvent::CommandCompleted {
                command_id: command.into(),
                error: None,
            },
        ],
    )
}

pub(super) fn disconnect_command(command: u64, connection: u64) -> RecordedCommand {
    RecordedCommand::Disconnect(DisconnectCommand {
        command_id: command.into(),
        connection_id: connection.into(),
    })
}

pub(super) fn disconnected_event(command: Option<u64>, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    }
}

pub(super) fn passive_disconnect_error_event(connection: u64, error: BleEventError) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id: connection.into(),
        result: ConnectionStateResult::Err { error },
    }
}

pub(super) fn command_completed(command: u64, error: Option<BleEventError>) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command.into(),
        error,
    }
}

pub(super) fn rssi_command(command: u64, connection: u64) -> RecordedCommand {
    RecordedCommand::ReadRssi(ReadRssiCommand {
        command_id: command.into(),
        connection_id: connection.into(),
    })
}

pub(super) fn rssi_value(command: u64, connection: u64, rssi: i16) -> BleEvent {
    BleEvent::RssiRead {
        command_id: command.into(),
        connection_id: connection.into(),
        rssi,
    }
}

pub(super) fn rssi_terminal(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command.into(),
        error: None,
    }
}

pub(super) fn gatt_scenario(command: u64, connection: u64, session: u64) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::DiscoverGatt(DiscoverGattCommand {
            command_id: command.into(),
            connection_id: connection.into(),
            gatt_session_id: session.into(),
        }),
        vec![
            BleEvent::GattDiscovered {
                command_id: command.into(),
                database: GattDatabase {
                    connection_id: connection.into(),
                    gatt_session_id: session.into(),
                    services: Vec::new(),
                },
            },
            BleEvent::CommandCompleted {
                command_id: command.into(),
                error: None,
            },
        ],
    )
}

pub(super) fn read_database() -> GattDatabase {
    GattDatabase {
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        services: vec![GattService {
            id: GattServiceId { value: 1 },
            uuid: BluetoothUuid {
                value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
            },
            primary: true,
            characteristics: vec![GattCharacteristic {
                id: GattCharacteristicId { value: 30 },
                uuid: BluetoothUuid {
                    value: "00002a37-0000-1000-8000-00805f9b34fb".to_owned(),
                },
                properties: CharacteristicProperties {
                    readable: true,
                    writable_with_response: false,
                    writable_without_response: false,
                    notifiable: false,
                    indicatable: false,
                },
                descriptors: Vec::new(),
            }],
        }],
    }
}

pub(super) fn read_discovery(command: u64) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::DiscoverGatt(DiscoverGattCommand {
            command_id: command.into(),
            connection_id: ConnectionId { value: 1 },
            gatt_session_id: GattSessionId { value: 2 },
        }),
        vec![
            BleEvent::GattDiscovered {
                command_id: command.into(),
                database: read_database(),
            },
            BleEvent::CommandCompleted {
                command_id: command.into(),
                error: None,
            },
        ],
    )
}

pub(super) fn notification_discovery(command: u64) -> EventScenario {
    let mut database = read_database();
    let properties = &mut database.services[0].characteristics[0].properties;
    properties.notifiable = true;
    properties.indicatable = true;
    EventScenario::emit_before_return(
        RecordedCommand::DiscoverGatt(DiscoverGattCommand {
            command_id: command.into(),
            connection_id: ConnectionId { value: 1 },
            gatt_session_id: GattSessionId { value: 2 },
        }),
        vec![
            BleEvent::GattDiscovered {
                command_id: command.into(),
                database,
            },
            BleEvent::CommandCompleted {
                command_id: command.into(),
                error: None,
            },
        ],
    )
}

pub(super) fn read_command(command: u64) -> RecordedCommand {
    RecordedCommand::ReadCharacteristic(ReadCharacteristicCommand {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId { value: 30 },
    })
}

pub(super) fn read_value(command: u64, value: &[u8]) -> BleEvent {
    BleEvent::CharacteristicRead {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId { value: 30 },
        value: value.to_vec(),
    }
}

pub(super) fn read_terminal(command: u64, error: Option<BleEventError>) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command.into(),
        error,
    }
}

pub(super) fn write_command(command: u64, value: &[u8], write_type: WriteType) -> RecordedCommand {
    RecordedCommand::WriteCharacteristic(WriteCharacteristicCommand {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId { value: 30 },
        value: value.to_vec(),
        write_type,
    })
}

pub(super) fn written(command: u64) -> BleEvent {
    BleEvent::CharacteristicWritten {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId { value: 30 },
    }
}

pub(super) fn notification_command(
    command: u64,
    subscription: u64,
    action: NotificationAction,
) -> RecordedCommand {
    RecordedCommand::SetNotifications(SetNotificationsCommand {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        subscription_id: subscription.into(),
        characteristic_id: GattCharacteristicId { value: 30 },
        action,
    })
}

pub(super) fn notification_state(
    command: u64,
    subscription: u64,
    state: NotificationState,
) -> BleEvent {
    BleEvent::NotificationStateChanged {
        command_id: command.into(),
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        subscription_id: subscription.into(),
        characteristic_id: GattCharacteristicId { value: 30 },
        state,
    }
}

pub(super) fn notification_value(subscription: u64) -> BleEvent {
    BleEvent::NotificationReceived {
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        subscription_id: subscription.into(),
        characteristic_id: GattCharacteristicId { value: 30 },
        value: vec![0xde, 0xad],
    }
}

pub(super) fn notification_enabled_scenario(command: u64, subscription: u64) -> EventScenario {
    EventScenario::emit_before_return(
        notification_command(
            command,
            subscription,
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        ),
        vec![
            notification_state(
                command,
                subscription,
                NotificationState::Enabled {
                    actual_mode: Some(NotificationMode::Notification),
                },
            ),
            read_terminal(command, None),
        ],
    )
}

pub(super) fn started_scan(command: u64) -> EventScenario {
    EventScenario::emit_before_return(
        RecordedCommand::StartScan(StartScanCommand {
            command_id: command.into(),
            scan_session_id: ScanSessionId { value: 1 },
            options: ScanOptions::default(),
        }),
        vec![
            BleEvent::ScanStarted {
                command_id: command.into(),
                scan_id: ScanSessionId { value: 1 },
            },
            BleEvent::CommandCompleted {
                command_id: command.into(),
                error: None,
            },
        ],
    )
}

pub(super) fn requested_stop(command: u64) -> BleEvent {
    BleEvent::ScanStopped {
        scan_id: ScanSessionId { value: 1 },
        result: ScanStopResult::Ok {
            reason: ScanStopReason::Requested {
                command_id: command.into(),
            },
        },
    }
}

pub(super) fn stop_command(command: u64) -> RecordedCommand {
    RecordedCommand::StopScan(StopScanCommand {
        command_id: command.into(),
        scan_session_id: ScanSessionId { value: 1 },
    })
}
