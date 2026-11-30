//! Host assembly: one BLE owner, driven by any Rust host (desktop, mobile, a test).
//!
//! This is an integration-layer host. It assembles a `SessionSupervisor` over the
//! selected backend: the supervisor owns the BLeng runtime, recovery policy and
//! resource-zero shutdown, so this crate only picks a backend, starts one
//! owner, and exposes the scan surface. Transport, UI, multi-client policy and
//! lifecycle stay with the caller; the core crates gain no runtime.
//!
//! The app-facing surface is BLeng, reached through the supervisor — never the
//! low-level `BleHub` and never the UniFFI layer.
//!
//! # Why some methods are `begin_*` and others are `await`ed
//!
//! A `begin_*` returns a handoff when the answer is not one value: a scan has a start **and** a
//! stream ([`ScanHandle`]), a connect has a link **and** an end (`ConnectionHandoff`), a
//! subscription has a confirmation **and** values (`NotificationHandoff`). Those callers need the
//! submission boundary without consuming the answer, and they need their own "this link ended"
//! fact, which a bare `Result` cannot carry. A one-shot request/response — `read_characteristic`,
//! `query_mtu`, `set_adapter_enabled`, … — has exactly one terminal and no stream, so it awaits
//! its own answer and the caller keeps nothing. `Ok` from either shape never means the BLE
//! operation succeeded; see the README's three rules.

use std::collections::BTreeSet;
use std::sync::Arc;

use blehub::{
    BackendCapabilities, BleHubError, GattCharacteristicId, GattDescriptorId, GattSessionId,
};
use bleng_protocol::OperationKindDto;
use bleng_supervisor::{
    AdapterSubmissionError, BondSubmissionError, ConnectionSubmissionError, NotificationHandoff,
    NotificationSource, NotificationSubmissionError, OwnerBackendIdentity, OwnerGeneration,
    RecoveryAttemptId, RecoveryContext, RecoveryError, RecoveryPolicyConfig, ScanDelivery,
    ScanSubmissionError, SessionSupervisor, SupervisorConfig, SupervisorError,
    SupervisorOperationError,
};

/// Re-exported so an adapter can name the peripheral id a resolution returns.
pub use blehub::PeripheralId;
/// Re-exported the contract types this crate hands back, so an adapter that only uses the
/// composition root never has to depend on `blehub`/`bleng` for a type name.
pub use blehub::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleBackend, BleEventError, BluetoothUuid,
    BondState, ConnectionId, ConnectionPriority, DeviceQueryKind, DeviceRecord, GattDatabase,
    MtuInfo, NotificationMode, NotificationModeRequest, ScanOptions, ScanSessionId, ScanStopReason,
    ScanStopResult, SubscriptionId, WriteType,
};
pub use bleng::NotificationSubscription;
/// Re-exported so a host can name the trait object a `PendingCommand` erases to.
pub use bleng::PendingOperation;
/// Re-exported operation handles and the facade error, so an adapter that only composes through
/// this crate can name what `begin_*` handed it without depending on `bleng` directly.
pub use bleng::{
    AdoptPlatformOperation, AssociateCompanionDeviceOperation, BlengError, BondOperation,
    CancelOutcome, ConnectOperation, DisableNotificationsOperation, DisconnectOperation,
    DiscoverGattOperation, EnableNotificationsOperation, MtuOperation, QueryDevicesOperation,
    ReadDescriptorOperation, ReadOperation, ReadRssiOperation, RefreshGattCacheOperation,
    SetAdapterEnabledOperation, SetConnectionPriorityOperation, StartScanOperation,
    StopScanOperation, WriteDescriptorOperation, WriteOperation,
};
/// Re-exported companion-presence lane for CLI/server consumers.
pub use bleng_supervisor::CompanionPresenceHandoff;
/// Re-exported submission handoffs, so a consumer can hold what `begin_*` returned.
pub use bleng_supervisor::ConnectionHandoff;
/// Re-exported owner-retirement snapshot for CLI/server consumers.
pub use bleng_supervisor::ResourceSnapshot;
/// Re-exported adapter observation lane for CLI/server consumers.
pub use bleng_supervisor::{AdapterDelivery, AdapterHandoff};
/// Re-exported bond progress lane, so a consumer can pull interim states.
pub use bleng_supervisor::{
    BondProgressDelivery, BondProgressEnd, BondProgressError, BondProgressStep,
};
pub use bleng_supervisor::{
    CompanionPresence, CompanionPresenceDelivery, CompanionPresenceDeliveryError,
    CompanionPresenceSubmissionError,
};
/// Re-exported connection-end lane types for CLI/server consumers.
pub use bleng_supervisor::{ConnectionEnd, ConnectionEndBy, ConnectionLane};
/// Re-exported so an adapter renders a failure exactly the way the FFI views do.
pub use bleng_supervisor::{
    FailureDomain, OperationFailure, bond_progress_failure, companion_presence_delivery_failure,
    notification_delivery_failure, scan_delivery_failure,
};
/// Re-exported notification lane types for CLI/server consumers.
pub use bleng_supervisor::{
    NotificationDelivery, NotificationDeliveryError, NotificationEndReason, NotificationEvent,
};
/// Re-exported so CLI/server consumers can match the scan lane without depending
/// on the supervisor crate directly. The delivery error comes with it: a pull that loses a
/// second consumer is a typed `PullBusy`, not a message to parse.
pub use bleng_supervisor::{ScanDeliveryError, ScanEvent};

#[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"))]
mod apple;

pub mod provider;
mod session;
mod wire;

pub use wire::{connection_end_by, notification_end_reason};

mod operation;

pub use operation::{
    InFlightOperation, OperationSlot, OperationTerminal, PendingCommand, SlotGuard,
};

pub use provider::{BackendChoice, ProviderError};

use session::{OwnerSession, OwnerSessionFactory};

/// Errors surfaced by the host. Every variant is a typed failure the CLI
/// can print; none of them is a panicking path.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("capabilities query failed: {0}")]
    Capabilities(#[from] BleHubError),
    #[error("recovery identity is invalid: {0}")]
    Recovery(#[from] RecoveryError),
    #[error("supervisor: {0}")]
    Supervisor(#[from] SupervisorError),
    #[error("scan submission: {0}")]
    Submission(#[from] ScanSubmissionError),
    #[error("connection submission: {0}")]
    Connection(#[from] ConnectionSubmissionError),
    #[error("notification submission: {0}")]
    Notification(#[from] NotificationSubmissionError),
    #[error("adapter observation: {0}")]
    Adapter(#[from] AdapterSubmissionError),
    #[error("companion presence observation: {0}")]
    CompanionPresence(#[from] CompanionPresenceSubmissionError),
    #[error("bond submission: {0}")]
    Bond(#[from] BondSubmissionError),
    #[error("operation submission: {0}")]
    Operation(#[from] SupervisorOperationError),
    #[error("BLeng: {0}")]
    Bleng(#[from] BlengError),
    #[error("scan delivery: {0}")]
    Delivery(#[from] ScanDeliveryError),
}

/// The one projection every adapter renders from a host error.
///
/// This is where `HostError` becomes `{ domain, code, message, platform? }`: the *table* is the
/// supervisor's, so the UniFFI views, the React Native bridge and a Tauri window cannot disagree
/// about what a failure is called. `domain` says which boundary answered — assembly and recovery are
/// `lifecycle`, a refused `begin_*` is `submission`, and a wait's own terminal is `operation`.
impl From<HostError> for OperationFailure {
    fn from(error: HostError) -> Self {
        match error {
            HostError::Provider(error) => {
                Self::new(FailureDomain::Lifecycle, "provider", &error.to_string())
            }
            HostError::Capabilities(error) => {
                Self::new(FailureDomain::Lifecycle, "capabilities", &error.to_string())
            }
            HostError::Recovery(error) => {
                Self::new(FailureDomain::Lifecycle, "recovery", &error.to_string())
            }
            HostError::Supervisor(error) => {
                Self::new(FailureDomain::Lifecycle, "supervisor", &error.to_string())
            }
            HostError::Submission(error) => error.into(),
            HostError::Connection(error) => error.into(),
            HostError::Notification(error) => error.into(),
            HostError::Adapter(error) => error.into(),
            HostError::CompanionPresence(error) => error.into(),
            HostError::Bond(error) => error.into(),
            HostError::Operation(error) => error.into(),
            // A wait's own terminal: the operation reached the engine and failed there.
            HostError::Bleng(error) => {
                bleng_supervisor::bleng_failure(FailureDomain::Operation, error)
            }
            HostError::Delivery(error) => scan_delivery_failure(error),
        }
    }
}

/// One assembled host: a started supervisor owner plus the scan surface.
///
/// Start-up already ran `initialize`, so [`Host::adapter_snapshot`] is the
/// platform's first observed adapter state, not a guess. The caller owns the
/// lifecycle; call [`Host::shutdown`] for a typed, resource-zero result.
pub struct Host {
    supervisor: SessionSupervisor,
    context: RecoveryContext,
    adapter_snapshot: AdapterSnapshot,
    capabilities: BackendCapabilities,
    /// The operation currently being awaited, if any. See [`OperationSlot`]: the daemon
    /// holds a clone so `cancel` does not have to wait for this host's mutex.
    slot: OperationSlot,
}

/// The canonical ids are plain `u64` newtypes at the contract boundary; the host
/// takes `u64` because that is what the protocol and the CLI speak.
fn connection(id: u64) -> ConnectionId {
    ConnectionId { value: id }
}

fn session(id: u64) -> GattSessionId {
    GattSessionId { value: id }
}

fn characteristic(id: u64) -> GattCharacteristicId {
    GattCharacteristicId { value: id }
}

fn descriptor(id: u64) -> GattDescriptorId {
    GattDescriptorId { value: id }
}

fn subscription(id: u64) -> SubscriptionId {
    SubscriptionId { value: id }
}

fn peripheral(id: u64) -> PeripheralId {
    PeripheralId { value: id }
}

impl Host {
    /// Selects a backend, assembles BLeng through the supervisor, and starts the
    /// initial owner.
    pub async fn assemble(choice: BackendChoice) -> Result<Self, HostError> {
        let backend = provider::backend(choice)?;
        Self::assemble_with(backend, choice.label()).await
    }

    /// Assembles the owner around a backend the caller already built.
    ///
    /// This is the seam a mobile host uses: on iOS and Android the platform's BLE stack must be
    /// created by the app's own code (CoreBluetooth needs a `CBCentralManager` in the app's
    /// process; Android needs the app's `BluetoothManager` and permission results), so the app
    /// hands the backend over instead of naming a [`BackendChoice`]. From here on the supervisor,
    /// the recovery policy and the resource-zero contract are the same path the daemon and the
    /// Tauri hosts run —
    /// `backend_label` is only the recovery identity ("apple", "android", …).
    pub async fn assemble_with(
        backend: Arc<dyn BleBackend>,
        backend_label: &str,
    ) -> Result<Self, HostError> {
        let capabilities = backend.capabilities()?;
        let context = RecoveryContext::new(
            OwnerBackendIdentity::new("host", backend_label)?,
            OwnerGeneration::new(1)?,
            RecoveryAttemptId::new(1)?,
        );
        let session = OwnerSession::new(context.clone(), backend);
        let factory = Arc::new(OwnerSessionFactory::new(session));
        let mut supervisor = SessionSupervisor::new(
            factory,
            SupervisorConfig {
                recovery: RecoveryPolicyConfig {
                    initial_context: context.clone(),
                    old_link: None,
                    expected_terminals: BTreeSet::new(),
                    allow_central_recreation: false,
                    allow_fresh_owner: false,
                },
                recovery_target: None,
            },
        )?;
        supervisor.configure_old_operation_barrier(None, BTreeSet::new())?;
        let start = supervisor.start().await?;
        Ok(Self {
            supervisor,
            context: start.context,
            adapter_snapshot: start.adapter_snapshot,
            capabilities,
            slot: OperationSlot::new(),
        })
    }

    /// A handle to "what this host is waiting on", usable while the host itself is
    /// borrowed by that wait.
    pub fn operation_slot(&self) -> OperationSlot {
        self.slot.clone()
    }

    /// Wraps a submitted operation as a [`PendingCommand`]: one submission path for every
    /// operation, so no method can reach an operation while skipping its typed identity, its slot
    /// recording or its cancellation.
    fn submit<O>(&self, kind: OperationKindDto, operation: Arc<O>) -> PendingCommand<O> {
        PendingCommand::new(kind, self.slot.clone(), operation)
    }

    /// Binds an operation a handoff already submitted to this host's submission identity.
    ///
    /// `begin_connect` and `begin_notifications` answer with a handoff, because the lane must be
    /// registered *before* the command reaches the platform. A host that wants to hold the
    /// submission itself (a window's operation table) wraps the handoff's operation here instead of
    /// inventing a second submission path.
    pub fn bind_command<O>(&self, kind: OperationKindDto, operation: Arc<O>) -> PendingCommand<O> {
        self.submit(kind, operation)
    }

    pub fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    pub fn adapter_snapshot(&self) -> &AdapterSnapshot {
        &self.adapter_snapshot
    }

    /// Opens an owner-scoped adapter observation lane. Each lane receives every
    /// snapshot offered after it was registered; the daemon keeps one and fans it out.
    pub fn begin_observe_adapter(&self) -> Result<AdapterHandoff, HostError> {
        Ok(self.supervisor.observe_adapter(&self.context)?)
    }

    /// Submits a radio power change. Success only means the platform accepted the request; the
    /// adapter lane reports the actual state.
    pub fn begin_set_adapter_enabled(
        &self,
        enabled: bool,
    ) -> Result<PendingCommand<SetAdapterEnabledOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_set_adapter_enabled(&self.context, enabled)?;
        Ok(self.submit(OperationKindDto::SetAdapterEnabled, operation))
    }

    /// Requests a radio power change and waits for its receipt.
    pub async fn set_adapter_enabled(
        &self,
        enabled: bool,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_set_adapter_enabled(enabled)?
            .wait(timeout_ms)
            .await
    }

    pub fn context(&self) -> &RecoveryContext {
        &self.context
    }

    /// Submits a scan start. `Ok` here only means the command was accepted; the
    /// typed start result is [`ScanHandle::wait_started`].
    pub fn begin_scan(&self, options: ScanOptions) -> Result<ScanHandle, HostError> {
        let handoff = self.supervisor.begin_scan_view(&self.context, options)?;
        Ok(ScanHandle {
            command: self.submit(OperationKindDto::ScanStart, handoff.operation),
            delivery: handoff.delivery,
        })
    }

    /// Submits a scan stop. The scan's end is observed on the scan lane; this receipt is the stop
    /// command's own terminal.
    pub fn begin_stop_scan(
        &self,
        session: ScanSessionId,
    ) -> Result<PendingCommand<StopScanOperation>, HostError> {
        let operation = self.supervisor.begin_stop_scan(&self.context, session)?;
        Ok(self.submit(OperationKindDto::ScanStop, operation))
    }

    /// Requests a scan stop and waits for its typed terminal.
    pub async fn stop_scan(
        &self,
        session: ScanSessionId,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_stop_scan(session)?.wait(timeout_ms).await
    }

    /// Shuts down the owner and validates native resource retirement.
    ///
    /// `&mut self`: shutdown consumes the owner. An adapter that shares the host keeps it behind
    /// a mutex and takes it out on the exit path.
    pub async fn shutdown(&mut self) -> Result<ResourceSnapshot, HostError> {
        Ok(self.supervisor.shutdown().await?)
    }

    /// Submits a connect. `Ok` only means accepted; the typed connection id is
    /// [`ConnectionHandoff::operation`]'s wait result.
    pub fn begin_connect(&self, peripheral_id: u64) -> Result<ConnectionHandoff, HostError> {
        Ok(self
            .supervisor
            .begin_connect_view(&self.context, peripheral(peripheral_id))?)
    }

    /// Submits a standing "connect whenever the peer appears" link.
    ///
    /// A separate verb, not a flag on [`Self::begin_connect`]: the contract differs, so a caller
    /// cannot pass `true` by accident and get a link it never asked to keep. The two production
    /// platforms express it by waiting (Android `autoConnect`, CoreBluetooth's pending connect);
    /// neither reconnects after the link ended. A backend that cannot express it refuses with
    /// `NotSupported` rather than silently connecting once.
    pub fn begin_auto_connect(&self, peripheral_id: u64) -> Result<ConnectionHandoff, HostError> {
        Ok(self.supervisor.begin_connect_view_with_options(
            &self.context,
            peripheral(peripheral_id),
            true,
        )?)
    }

    /// Submits a disconnect. The link's end is the connection lane's fact, not this receipt.
    pub fn begin_disconnect(
        &self,
        connection_id: u64,
    ) -> Result<PendingCommand<DisconnectOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_disconnect(&self.context, connection(connection_id))?;
        Ok(self.submit(OperationKindDto::Disconnect, operation))
    }

    pub async fn disconnect(&self, connection_id: u64, timeout_ms: u64) -> Result<(), HostError> {
        self.begin_disconnect(connection_id)?.wait(timeout_ms).await
    }

    /// Submits a GATT discovery. The topology is the wait result, and its session id is new on
    /// every discovery.
    pub fn begin_discover_gatt(
        &self,
        connection_id: u64,
    ) -> Result<PendingCommand<DiscoverGattOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_discover_gatt(&self.context, connection(connection_id))?;
        Ok(self.submit(OperationKindDto::DiscoverGatt, operation))
    }

    pub async fn discover_gatt(
        &self,
        connection_id: u64,
        timeout_ms: u64,
    ) -> Result<GattDatabase, HostError> {
        self.begin_discover_gatt(connection_id)?
            .wait(timeout_ms)
            .await
    }

    pub fn begin_read_characteristic(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
    ) -> Result<PendingCommand<ReadOperation>, HostError> {
        let operation = self.supervisor.begin_read_characteristic(
            &self.context,
            connection(connection_id),
            session(session_id),
            characteristic(characteristic_id),
        )?;
        Ok(self.submit(OperationKindDto::ReadCharacteristic, operation))
    }

    pub async fn read_characteristic(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, HostError> {
        self.begin_read_characteristic(connection_id, session_id, characteristic_id)?
            .wait(timeout_ms)
            .await
    }

    pub fn begin_write_characteristic(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        value: Vec<u8>,
        write_type: WriteType,
    ) -> Result<PendingCommand<WriteOperation>, HostError> {
        let operation = self.supervisor.begin_write_characteristic(
            &self.context,
            connection(connection_id),
            session(session_id),
            characteristic(characteristic_id),
            value,
            write_type,
        )?;
        Ok(self.submit(OperationKindDto::WriteCharacteristic, operation))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn write_characteristic(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        value: Vec<u8>,
        write_type: WriteType,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_write_characteristic(
            connection_id,
            session_id,
            characteristic_id,
            value,
            write_type,
        )?
        .wait(timeout_ms)
        .await
    }

    pub fn begin_read_descriptor(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        descriptor_id: u64,
    ) -> Result<PendingCommand<ReadDescriptorOperation>, HostError> {
        let operation = self.supervisor.begin_read_descriptor(
            &self.context,
            connection(connection_id),
            session(session_id),
            characteristic(characteristic_id),
            descriptor(descriptor_id),
        )?;
        Ok(self.submit(OperationKindDto::ReadDescriptor, operation))
    }

    pub async fn read_descriptor(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        descriptor_id: u64,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, HostError> {
        self.begin_read_descriptor(connection_id, session_id, characteristic_id, descriptor_id)?
            .wait(timeout_ms)
            .await
    }

    /// Submits a descriptor write. A receipt is not a read-back; read the descriptor to see what
    /// the peer actually holds.
    pub fn begin_write_descriptor(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        descriptor_id: u64,
        value: Vec<u8>,
    ) -> Result<PendingCommand<WriteDescriptorOperation>, HostError> {
        let operation = self.supervisor.begin_write_descriptor(
            &self.context,
            connection(connection_id),
            session(session_id),
            characteristic(characteristic_id),
            descriptor(descriptor_id),
            value,
        )?;
        Ok(self.submit(OperationKindDto::WriteDescriptor, operation))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn write_descriptor(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        descriptor_id: u64,
        value: Vec<u8>,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_write_descriptor(
            connection_id,
            session_id,
            characteristic_id,
            descriptor_id,
            value,
        )?
        .wait(timeout_ms)
        .await
    }

    /// Connected RSSI is a bounded request/response, not a subscription.
    pub fn begin_read_rssi(
        &self,
        connection_id: u64,
    ) -> Result<PendingCommand<ReadRssiOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_read_rssi(&self.context, connection(connection_id))?;
        Ok(self.submit(OperationKindDto::ReadRssi, operation))
    }

    pub async fn read_rssi(&self, connection_id: u64, timeout_ms: u64) -> Result<i16, HostError> {
        self.begin_read_rssi(connection_id)?.wait(timeout_ms).await
    }

    /// Queries the link's MTU and payload limits without asking the platform to negotiate.
    pub fn begin_query_mtu(
        &self,
        connection_id: u64,
    ) -> Result<PendingCommand<MtuOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_query_mtu(&self.context, connection(connection_id))?;
        Ok(self.submit(OperationKindDto::Mtu, operation))
    }

    pub async fn query_mtu(
        &self,
        connection_id: u64,
        timeout_ms: u64,
    ) -> Result<MtuInfo, HostError> {
        self.begin_query_mtu(connection_id)?.wait(timeout_ms).await
    }

    /// Submits an MTU request. The result is the platform's snapshot, never an echo of `mtu`.
    pub fn begin_request_mtu(
        &self,
        connection_id: u64,
        mtu: u16,
    ) -> Result<PendingCommand<MtuOperation>, HostError> {
        let operation =
            self.supervisor
                .begin_request_mtu(&self.context, connection(connection_id), mtu)?;
        Ok(self.submit(OperationKindDto::Mtu, operation))
    }

    pub async fn request_mtu(
        &self,
        connection_id: u64,
        mtu: u16,
        timeout_ms: u64,
    ) -> Result<MtuInfo, HostError> {
        self.begin_request_mtu(connection_id, mtu)?
            .wait(timeout_ms)
            .await
    }

    /// A successful terminal only means the platform accepted the request; no platform reports the
    /// effective scheduling back.
    pub fn begin_set_connection_priority(
        &self,
        connection_id: u64,
        priority: ConnectionPriority,
    ) -> Result<PendingCommand<SetConnectionPriorityOperation>, HostError> {
        let operation = self.supervisor.begin_set_connection_priority(
            &self.context,
            connection(connection_id),
            priority,
        )?;
        Ok(self.submit(OperationKindDto::SetConnectionPriority, operation))
    }

    pub async fn set_connection_priority(
        &self,
        connection_id: u64,
        priority: ConnectionPriority,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_set_connection_priority(connection_id, priority)?
            .wait(timeout_ms)
            .await
    }

    /// Asks the platform to drop its cached GATT topology. On success the engine drops this
    /// connection's discovered topology too, so a later discovery yields a new session.
    pub fn begin_refresh_gatt_cache(
        &self,
        connection_id: u64,
    ) -> Result<PendingCommand<RefreshGattCacheOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_refresh_gatt_cache(&self.context, connection(connection_id))?;
        Ok(self.submit(OperationKindDto::RefreshGattCache, operation))
    }

    pub async fn refresh_gatt_cache(
        &self,
        connection_id: u64,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_refresh_gatt_cache(connection_id)?
            .wait(timeout_ms)
            .await
    }

    /// Submits a bond. The progress lane is bound to the submission, so an interim `bonding` state
    /// cannot be missed; the terminal receipt stays on [`PendingCommand::wait`].
    ///
    /// A bond receipt is the platform's terminal state (`Bonded` for create, `None` for removal).
    /// It is not a promise that encryption was negotiated.
    pub fn begin_bond(
        &self,
        connection_id: u64,
        pin: Option<String>,
    ) -> Result<BondPending, HostError> {
        let handoff = self.supervisor.begin_create_bond_view(
            &self.context,
            connection(connection_id),
            pin,
        )?;
        Ok(BondPending {
            command: self.submit(OperationKindDto::Bond, handoff.operation),
            progress: handoff.lane,
        })
    }

    /// Submits the reverse bond direction. Success is the platform-reported `None` state.
    pub fn begin_remove_bond(&self, connection_id: u64) -> Result<BondPending, HostError> {
        let handoff = self
            .supervisor
            .begin_remove_bond_view(&self.context, connection(connection_id))?;
        Ok(BondPending {
            command: self.submit(OperationKindDto::Bond, handoff.operation),
            progress: handoff.lane,
        })
    }

    pub async fn create_bond(
        &self,
        connection_id: u64,
        pin: Option<String>,
        timeout_ms: u64,
    ) -> Result<BondState, HostError> {
        self.begin_bond(connection_id, pin)?
            .command
            .wait(timeout_ms)
            .await
    }

    pub async fn remove_bond(
        &self,
        connection_id: u64,
        timeout_ms: u64,
    ) -> Result<BondState, HostError> {
        self.begin_remove_bond(connection_id)?
            .command
            .wait(timeout_ms)
            .await
    }

    /// Read-only system inventory. Records are not connectable capabilities.
    pub fn begin_query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
    ) -> Result<PendingCommand<QueryDevicesOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_query_devices(&self.context, kind, service_uuids)?;
        Ok(self.submit(OperationKindDto::QueryDevices, operation))
    }

    pub async fn query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
        timeout_ms: u64,
    ) -> Result<Vec<DeviceRecord>, HostError> {
        self.begin_query_devices(kind, service_uuids)?
            .wait(timeout_ms)
            .await
    }

    /// Resolves one platform identity into a peripheral id, without scanning.
    pub fn begin_adopt_platform(
        &self,
        platform_id: String,
    ) -> Result<PendingCommand<AdoptPlatformOperation>, HostError> {
        let operation = self
            .supervisor
            .begin_adopt_platform(&self.context, platform_id)?;
        Ok(self.submit(OperationKindDto::AdoptPlatform, operation))
    }

    pub async fn adopt_platform(
        &self,
        platform_id: String,
        timeout_ms: u64,
    ) -> Result<PeripheralId, HostError> {
        self.begin_adopt_platform(platform_id)?
            .wait(timeout_ms)
            .await
    }

    /// Submits one companion-device association.
    ///
    /// Success is the platform's association receipt, never a present device or a link; the
    /// companion inventory is the list. A platform without a companion model (macOS and the dev
    /// fake) refuses with a typed `NotSupported`. `notify_on_device_nearby` is fixed to `false`: it
    /// grants the app a wake-up privilege, which a host must opt into itself rather than have a
    /// library do on its behalf.
    pub fn begin_associate_companion(
        &self,
        service_uuids: Vec<BluetoothUuid>,
        display_name: Option<String>,
    ) -> Result<PendingCommand<AssociateCompanionDeviceOperation>, HostError> {
        let operation = self.supervisor.begin_associate_companion(
            &self.context,
            service_uuids,
            display_name,
            None,
            false,
        )?;
        Ok(self.submit(OperationKindDto::AssociateCompanion, operation))
    }

    pub async fn associate_companion(
        &self,
        service_uuids: Vec<BluetoothUuid>,
        display_name: Option<String>,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_associate_companion(service_uuids, display_name)?
            .wait(timeout_ms)
            .await
    }

    /// Opens an owner-scoped companion-presence lane. Presence is an association fact, not a link,
    /// and the lane is edge-triggered: it reports transitions observed after it was installed.
    pub fn begin_companion_presence(&self) -> Result<CompanionPresenceHandoff, HostError> {
        Ok(self.supervisor.observe_companion_presence(&self.context)?)
    }

    /// Submits an enable-subscription. `Ok` only means accepted; the typed subscription is
    /// [`NotificationHandoff::operation`]'s wait result.
    pub fn begin_notifications(
        &self,
        connection_id: u64,
        session_id: u64,
        characteristic_id: u64,
        mode: NotificationModeRequest,
    ) -> Result<NotificationHandoff, HostError> {
        Ok(self.supervisor.begin_notifications_view(
            &self.context,
            NotificationSource {
                connection: connection(connection_id),
                session: session(session_id),
                characteristic: characteristic(characteristic_id),
            },
            mode,
        )?)
    }

    /// Submits a subscription disable. A disable receipt is not proof the peer stopped sending;
    /// the subscription lane reports its own end.
    pub fn begin_disable_notifications(
        &self,
        connection_id: u64,
        session_id: u64,
        subscription_id: u64,
    ) -> Result<PendingCommand<DisableNotificationsOperation>, HostError> {
        let operation = self.supervisor.begin_disable_notifications(
            &self.context,
            connection(connection_id),
            session(session_id),
            subscription(subscription_id),
        )?;
        Ok(self.submit(OperationKindDto::Unsubscribe, operation))
    }

    pub async fn disable_notifications(
        &self,
        connection_id: u64,
        session_id: u64,
        subscription_id: u64,
        timeout_ms: u64,
    ) -> Result<(), HostError> {
        self.begin_disable_notifications(connection_id, session_id, subscription_id)?
            .wait(timeout_ms)
            .await
    }
}

/// One submitted bond: its terminal receipt and its interim progress lane.
///
/// Both directions share the shape because both report progress; `command.wait` is the receipt and
/// `progress.next_state` is observation only.
pub struct BondPending {
    pub command: PendingCommand<BondOperation>,
    pub progress: Arc<BondProgressDelivery>,
}

/// One submitted scan: its single-consumer start result and its advertisement lane.
pub struct ScanHandle {
    command: PendingCommand<StartScanOperation>,
    delivery: Arc<ScanDelivery>,
}

impl ScanHandle {
    /// The submission, so a host can treat a scan start like every other `begin_*`: one operation
    /// table, one cancel path, one place that knows "what is in flight".
    pub fn command(&self) -> PendingCommand<StartScanOperation> {
        self.command.clone()
    }

    /// The start operation, so a caller that is waiting on [`ScanHandle::wait_started`]
    /// can cancel it through the host's operation slot.
    pub fn operation(&self) -> Arc<StartScanOperation> {
        self.command.operation()
    }

    /// Consumes the start result. The timeout starts when this is called.
    pub async fn wait_started(&self, timeout_ms: u64) -> Result<ScanSessionId, HostError> {
        self.command.wait(timeout_ms).await
    }

    /// Requests scan-start cancellation without consuming its result. The answer is typed:
    /// "already terminal" and "not cancellable" are normal negatives, not errors.
    pub async fn cancel_start(&self) -> Result<CancelOutcome, HostError> {
        self.command.cancel().await
    }

    /// Awaits the next lane event. Advertisements and a lane terminal arrive here;
    /// the confirmed start comes from [`Self::wait_started`] instead. This future
    /// is cancel-safe: dropping it (for a caller deadline) never stops scanning.
    pub async fn next_event(&self) -> Result<ScanEvent, HostError> {
        Ok(self.delivery.next_event().await?)
    }

    /// Whether this lane has observed a confirmed start that has not ended.
    pub fn is_scanning(&self) -> bool {
        self.delivery.is_scanning()
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
