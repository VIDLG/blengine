//! Caller-facing Bleng capability facade and private-runtime boundary.
//!
//! Every BLE command enters through one canonical two-phase boundary: synchronous bounded
//! submission (`begin_*` -> [`Operation<T>`]) followed by asynchronous `wait(timeout_ms)` and
//! independent `cancel()`. Dropping a handle retires caller delivery without implying native
//! rollback.

use std::{future::Future, sync::Arc, time::Duration};

use bleng_core::{
    AdapterSnapshot, BackendCapabilities, BackendError, BleBackend, BluetoothUuid, CommandId,
    ConnectionId, ConnectionPriority, DeviceQueryKind, GattCharacteristicId, GattDescriptorId,
    GattSessionId, NotificationModeRequest, OperationKind, PeripheralId, PhyPreference,
    ScanOptions, ScanSessionId, SubscriptionId, WriteType,
};
use tokio::{sync::watch, time::Instant};

use super::{
    cleanup::{ResourceSnapshot, backend_detail, verify_resource_zero},
    error::BlengError,
    lanes::{
        AdapterDelivery, BondHandoff, CompanionPresenceDelivery, ConnectionHandoff, GattHandoff,
        GattSessionValidity, LaneSubmissionError, NotificationHandoff, NotificationSource,
        ScanHandoff,
    },
    runtime,
};

mod operations;

use operations::cancel_outcome;
pub use operations::{
    AdoptPlatformOperation, BondOperation, CancelHandle, CancelOutcome, ConnectOperation,
    DisableNotificationsOperation, DisconnectOperation, DiscoverGattOperation,
    EnableNotificationsOperation, InitializeOperation, MtuOperation, NotificationSubscription,
    Operation, PhyOperation, QueryDevicesOperation, ReadDescriptorOperation, ReadOperation,
    ReadRssiOperation, RefreshGattCacheOperation, SetConnectionPriorityOperation,
    StartScanOperation, StopScanOperation, WriteDescriptorOperation, WriteOperation,
};

fn validate_timeout(milliseconds: u64) -> Result<Duration, BlengError> {
    if !(1..=bleng_core::MAX_OPERATION_TIMEOUT_MS).contains(&milliseconds) {
        return Err(BlengError::InvalidTimeout);
    }
    Ok(Duration::from_millis(milliseconds))
}

fn completion_deadline(timeout_ms: u64) -> Result<Instant, BlengError> {
    let timeout = validate_timeout(timeout_ms)?;
    Ok(Instant::now() + timeout)
}

async fn run_with_deadline<T: Send + 'static>(
    owner: &Arc<runtime::RuntimeOwner>,
    timeout_ms: u64,
    future: impl Future<Output = T> + Send + 'static,
) -> Result<T, BlengError> {
    let deadline = completion_deadline(timeout_ms)?;
    let aborted = owner.aborted_tasks();
    owner
        .run_task(async move {
            // Let any previously dropped observation task release its `PullGuard` on `bleng-owner`
            // before polling a fresh pull on the same lane. Running this inside the single private
            // task keeps first-poll scheduling eager.
            if aborted.has_pending() {
                tokio::time::timeout_at(deadline, aborted.wait_drained())
                    .await
                    .map_err(|_| BlengError::Timeout)?;
            }
            // timeout_at polls the inner future first. An expired pull must not
            // consume a ready item, even when the owner was slow to resume it.
            let mut future = std::pin::pin!(future);
            let checked = std::future::poll_fn(|cx| {
                if Instant::now() >= deadline {
                    return std::task::Poll::Ready(Err(BlengError::Timeout));
                }
                future.as_mut().poll(cx).map(Ok)
            });
            tokio::time::timeout_at(deadline, checked)
                .await
                .map_err(|_| BlengError::Timeout)?
        })
        .await?
}

/// A host that reopens owners can keep this counter so stale scan, connection,
/// GATT session and subscription IDs never address a later owner's resources.
/// It retains no runtime or backend. Peripheral identifiers remain backend-local.
#[derive(Default)]
pub struct ResourceScope(Arc<runtime::IdGenerator>);

impl ResourceScope {
    /// Like [`Bleng::open`], sharing only the resource ID sequence across calls.
    pub async fn open(
        &self,
        backend: Arc<dyn BleBackend>,
        init_timeout: Duration,
    ) -> Result<(Arc<Bleng>, AdapterSnapshot), BlengError> {
        let timeout_ms = u64::try_from(init_timeout.as_millis()).unwrap_or(u64::MAX);
        let _ = validate_timeout(timeout_ms)?;
        let owner = runtime::RuntimeOwner::with_resource_ids(Arc::clone(&self.0))
            .map_err(|_| BlengError::WorkerStopped)?;
        let bleng = Arc::new(Bleng {
            owner: Arc::new(owner),
        });
        let result = async {
            bleng.assemble_backend(backend).await?;
            bleng.begin_initialize()?.wait(timeout_ms).await
        }
        .await;
        let startup = match result {
            Ok(snapshot) => return Ok((bleng, snapshot)),
            Err(startup) => startup,
        };
        let rollback = bleng.shutdown_checked().await;
        let Err(mut cleanup) = rollback else {
            return Err(startup);
        };
        let replay = cleanup.replays_assembly_failure(&startup);
        let worker_replay = matches!(startup, BlengError::WorkerStopped);
        let primary = bleng_core::OperationFailure::from(startup);
        let cleanup_class = match &cleanup {
            BlengError::Cleanup { .. } => "backend_cleanup",
            BlengError::WorkerStopped => "worker_stopped",
            _ => "other",
        };
        tracing::error!(
            target: "bleng::cleanup",
            startup_code = %primary.code,
            cleanup_class,
            "startup and rollback both failed"
        );
        let startup = format!("{}: {}", primary.code, primary.message);
        match &mut cleanup {
            BlengError::Cleanup { error } if !replay => {
                backend_detail(error)
                    .insert_str(0, &format!("startup failed ({startup}), rollback failed: "));
            }
            BlengError::WorkerStopped if !worker_replay => {
                return Err(BlengError::RollbackWorkerStopped { startup });
            }
            _ => {}
        }
        Err(cleanup)
    }
}

pub struct Bleng {
    owner: Arc<runtime::RuntimeOwner>,
}

impl Drop for Bleng {
    fn drop(&mut self) {
        // Handles retain only executor/result access, not an open backend lifecycle.
        // Explicit shutdown remains the cleanup completion/error barrier.
        self.owner.request_close();
    }
}

impl Bleng {
    fn begin_op<M: runtime::OperationSpec, K>(
        &self,
        kind: K,
        make_message: impl FnOnce(runtime::OperationSubmission<M::Resource>) -> M,
    ) -> Result<Arc<Operation<M::Output, K>>, BlengError> {
        self.submit_op(kind, None, make_message)
    }

    fn submit_op<M: runtime::OperationSpec, K>(
        &self,
        kind: K,
        attach: Option<runtime::AttachStart<'_>>,
        make_message: impl FnOnce(runtime::OperationSubmission<M::Resource>) -> M,
    ) -> Result<Arc<Operation<M::Output, K>>, BlengError> {
        let handoff = self.owner.submit_operation(attach, make_message)?;
        Ok(Arc::new(Operation::new(
            Arc::clone(&self.owner),
            kind,
            handoff,
        )))
    }

    pub fn new() -> Result<Arc<Self>, BlengError> {
        Ok(Arc::new(Self {
            owner: Arc::new(runtime::RuntimeOwner::new().map_err(|_| BlengError::WorkerStopped)?),
        }))
    }

    /// Assembles `backend`, initializes the adapter within `init_timeout`, and shuts down on failure.
    pub async fn open(
        backend: Arc<dyn BleBackend>,
        init_timeout: Duration,
    ) -> Result<(Arc<Self>, AdapterSnapshot), BlengError> {
        ResourceScope::default().open(backend, init_timeout).await
    }

    /// Runs one bounded observation on this owner's single runtime without pinning [`Bleng`]
    /// across the returned future.
    pub fn observe_with_timeout<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &self,
        timeout_ms: u64,
        observation: F,
    ) -> impl Future<Output = Result<T, BlengError>> + Send + 'static + use<T, F> {
        let owner = Arc::clone(&self.owner);
        async move { run_with_deadline(&owner, timeout_ms, observation).await }
    }

    pub fn adapter_snapshot(&self) -> AdapterSnapshot {
        self.owner.observations().adapter_snapshot()
    }

    pub fn watch_adapter(&self) -> watch::Receiver<AdapterSnapshot> {
        self.owner.observations().watch_adapter()
    }

    pub fn capabilities(&self) -> Option<BackendCapabilities> {
        self.owner.capabilities()
    }

    pub fn observe_adapter(&self) -> Result<Arc<AdapterDelivery>, LaneSubmissionError> {
        self.owner.observations().observe_adapter()
    }

    pub fn observe_companion_presence(
        &self,
    ) -> Result<Arc<CompanionPresenceDelivery>, LaneSubmissionError> {
        self.owner.observations().observe_companion_presence()
    }

    pub fn begin_scan_lane(
        &self,
        options: ScanOptions,
    ) -> Result<ScanHandoff, LaneSubmissionError> {
        self.owner
            .observations()
            .submit_scan(|attach| self.start_scan(options, Some(attach)))
    }

    pub fn begin_connect_lane(
        &self,
        peripheral: PeripheralId,
        auto_connect: bool,
    ) -> Result<ConnectionHandoff, LaneSubmissionError> {
        self.owner
            .observations()
            .submit_connect(|| self.begin_connect_with_options(peripheral, auto_connect))
    }

    pub fn begin_enable_notifications_lane(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        mode: NotificationModeRequest,
    ) -> Result<NotificationHandoff, LaneSubmissionError> {
        let source = NotificationSource {
            connection,
            session,
            characteristic,
        };
        self.owner
            .observations()
            .submit_notifications(source, |attach| {
                self.enable_notifications(source, mode, Some(attach))
            })
    }

    pub fn begin_create_bond_lane(
        &self,
        connection: ConnectionId,
        pin: Option<String>,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.bond_lane(connection, runtime::BondAction::Create { pin })
    }

    pub fn begin_remove_bond_lane(
        &self,
        connection: ConnectionId,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.bond_lane(connection, runtime::BondAction::Remove)
    }

    fn bond_lane(
        &self,
        connection: ConnectionId,
        action: runtime::BondAction,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.owner
            .observations()
            .submit_bond(connection, action.success_state(), |attach| {
                self.bond(connection, action, Some(attach))
            })
    }

    pub async fn assemble_backend(&self, backend: Arc<dyn BleBackend>) -> Result<(), BlengError> {
        let owner = Arc::clone(&self.owner);
        self.owner
            .run_task(async move { owner.assemble_backend(backend).await })
            .await?
            .map_err(BlengError::from)
    }

    /// Cancels by ID when the typed operation handle is unavailable.
    pub async fn cancel_operation(
        &self,
        command_id: CommandId,
    ) -> Result<CancelOutcome, BlengError> {
        let owner = Arc::clone(&self.owner);
        let result = self
            .owner
            .run_task(async move { owner.cancel_operation(command_id).await })
            .await?
            .map_err(BlengError::from);
        cancel_outcome(result)
    }

    pub fn begin_initialize(&self) -> Result<Arc<InitializeOperation>, BlengError> {
        self.begin_op((), |submission| runtime::BeginInitialize { submission })
    }

    pub fn begin_start_scan(
        &self,
        options: ScanOptions,
    ) -> Result<Arc<StartScanOperation>, BlengError> {
        self.start_scan(options, None)
    }

    fn start_scan(
        &self,
        options: ScanOptions,
        attach: Option<runtime::AttachStart<'_>>,
    ) -> Result<Arc<StartScanOperation>, BlengError> {
        self.submit_op(OperationKind::ScanStart, attach, |submission| {
            runtime::BeginScan {
                submission,
                options,
            }
        })
    }

    pub fn begin_stop_scan(
        &self,
        session: ScanSessionId,
    ) -> Result<Arc<StopScanOperation>, BlengError> {
        self.begin_op(OperationKind::ScanStop, |submission| runtime::BeginStop {
            submission,
            session,
        })
    }

    pub fn begin_connect(
        &self,
        peripheral: PeripheralId,
    ) -> Result<Arc<ConnectOperation>, BlengError> {
        self.begin_connect_with_options(peripheral, false)
    }

    pub fn begin_connect_with_options(
        &self,
        peripheral: PeripheralId,
        auto_connect: bool,
    ) -> Result<Arc<ConnectOperation>, BlengError> {
        self.begin_op(OperationKind::Connect, |submission| runtime::BeginConnect {
            submission,
            peripheral_id: peripheral,
            auto_connect,
        })
    }

    pub fn begin_disconnect(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<DisconnectOperation>, BlengError> {
        self.begin_op(OperationKind::Disconnect, |submission| {
            runtime::BeginDisconnect {
                submission,
                connection,
            }
        })
    }

    pub fn begin_discover_gatt(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<DiscoverGattOperation>, BlengError> {
        self.discover_gatt(connection, None)
    }

    /// Register lifetime observation before dispatch so even invalidation before `wait` is retained.
    pub fn begin_discover_gatt_lane(
        &self,
        connection: ConnectionId,
    ) -> Result<GattHandoff, BlengError> {
        let (validity, guard) = GattSessionValidity::pair();
        let operation = self.discover_gatt(connection, Some(guard))?;
        Ok(GattHandoff {
            operation,
            validity,
        })
    }

    fn discover_gatt(
        &self,
        connection: ConnectionId,
        validity: Option<tokio_util::sync::DropGuard>,
    ) -> Result<Arc<DiscoverGattOperation>, BlengError> {
        self.begin_op(OperationKind::DiscoverGatt, |submission| {
            runtime::BeginDiscoverGatt {
                submission,
                connection,
                validity,
            }
        })
    }

    pub fn begin_read_characteristic(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
    ) -> Result<Arc<ReadOperation>, BlengError> {
        self.begin_op(OperationKind::ReadCharacteristic, |submission| {
            runtime::BeginRead {
                submission,
                connection,
                session,
                characteristic,
            }
        })
    }

    pub fn begin_write_characteristic(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        value: Vec<u8>,
        write_type: WriteType,
    ) -> Result<Arc<WriteOperation>, BlengError> {
        self.begin_op(OperationKind::WriteCharacteristic, |submission| {
            runtime::BeginWrite {
                submission,
                connection,
                session,
                characteristic,
                value,
                write_type,
            }
        })
    }

    pub fn begin_read_descriptor(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
    ) -> Result<Arc<ReadDescriptorOperation>, BlengError> {
        self.begin_op(OperationKind::ReadDescriptor, |submission| {
            runtime::BeginReadDescriptor {
                submission,
                connection,
                session,
                characteristic,
                descriptor,
            }
        })
    }

    pub fn begin_write_descriptor(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
        value: Vec<u8>,
    ) -> Result<Arc<WriteDescriptorOperation>, BlengError> {
        self.begin_op(OperationKind::WriteDescriptor, |submission| {
            runtime::BeginWriteDescriptor {
                submission,
                connection,
                session,
                characteristic,
                descriptor,
                value,
            }
        })
    }

    pub fn begin_enable_notifications(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        mode: NotificationModeRequest,
    ) -> Result<Arc<EnableNotificationsOperation>, BlengError> {
        self.enable_notifications(
            NotificationSource {
                connection,
                session,
                characteristic,
            },
            mode,
            None,
        )
    }

    fn enable_notifications(
        &self,
        source: NotificationSource,
        mode: NotificationModeRequest,
        attach: Option<runtime::AttachStart<'_>>,
    ) -> Result<Arc<EnableNotificationsOperation>, BlengError> {
        self.submit_op(OperationKind::Subscribe, attach, |submission| {
            runtime::BeginEnableNotifications {
                submission,
                connection: source.connection,
                session: source.session,
                characteristic: source.characteristic,
                mode,
            }
        })
    }

    pub fn begin_disable_notifications(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        subscription: SubscriptionId,
    ) -> Result<Arc<DisableNotificationsOperation>, BlengError> {
        self.begin_op(OperationKind::Unsubscribe, |submission| {
            runtime::BeginDisableNotifications {
                submission,
                connection,
                session,
                subscription,
            }
        })
    }

    pub fn begin_read_rssi(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<ReadRssiOperation>, BlengError> {
        self.begin_op(OperationKind::ReadRssi, |submission| runtime::BeginRssi {
            submission,
            connection,
        })
    }

    pub fn begin_request_mtu(
        &self,
        connection: ConnectionId,
        mtu: u16,
    ) -> Result<Arc<MtuOperation>, BlengError> {
        self.mtu(connection, Some(mtu))
    }

    pub fn begin_query_mtu(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<MtuOperation>, BlengError> {
        self.mtu(connection, None)
    }

    fn mtu(
        &self,
        connection: ConnectionId,
        request: Option<u16>,
    ) -> Result<Arc<MtuOperation>, BlengError> {
        self.begin_op(OperationKind::Mtu, |submission| runtime::BeginMtu {
            submission,
            connection,
            request,
        })
    }

    pub fn begin_query_phy(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<PhyOperation>, BlengError> {
        self.phy(connection, None)
    }

    pub fn begin_request_phy(
        &self,
        connection: ConnectionId,
        preference: PhyPreference,
    ) -> Result<Arc<PhyOperation>, BlengError> {
        self.phy(connection, Some(preference))
    }

    fn phy(
        &self,
        connection: ConnectionId,
        request: Option<PhyPreference>,
    ) -> Result<Arc<PhyOperation>, BlengError> {
        self.begin_op(OperationKind::Phy, |submission| runtime::BeginPhy {
            submission,
            connection,
            request,
        })
    }

    pub fn begin_set_connection_priority(
        &self,
        connection: ConnectionId,
        priority: ConnectionPriority,
    ) -> Result<Arc<SetConnectionPriorityOperation>, BlengError> {
        self.begin_op(OperationKind::SetConnectionPriority, |submission| {
            runtime::BeginSetConnectionPriority {
                submission,
                connection,
                priority,
            }
        })
    }

    pub fn begin_query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
    ) -> Result<Arc<QueryDevicesOperation>, BlengError> {
        self.begin_op(OperationKind::QueryDevices, |submission| {
            runtime::BeginQueryDevices {
                submission,
                kind,
                service_uuids,
            }
        })
    }

    pub fn begin_adopt_platform(
        &self,
        platform_id: String,
    ) -> Result<Arc<AdoptPlatformOperation>, BlengError> {
        self.begin_op(OperationKind::AdoptPlatform, |submission| {
            runtime::BeginAdoptPlatform {
                submission,
                platform_id,
            }
        })
    }

    pub fn begin_create_bond(
        &self,
        connection: ConnectionId,
        pin: Option<String>,
    ) -> Result<Arc<BondOperation>, BlengError> {
        self.bond(connection, runtime::BondAction::Create { pin }, None)
    }

    pub fn begin_remove_bond(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<BondOperation>, BlengError> {
        self.bond(connection, runtime::BondAction::Remove, None)
    }

    fn bond(
        &self,
        connection: ConnectionId,
        action: runtime::BondAction,
        attach: Option<runtime::AttachStart<'_>>,
    ) -> Result<Arc<BondOperation>, BlengError> {
        self.submit_op(OperationKind::Bond, attach, |submission| {
            runtime::BeginBond {
                submission,
                connection,
                action,
            }
        })
    }

    pub fn begin_refresh_gatt_cache(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<RefreshGattCacheOperation>, BlengError> {
        self.begin_op(OperationKind::RefreshGattCache, |submission| {
            runtime::BeginRefreshGattCache {
                submission,
                connection,
            }
        })
    }

    /// Returns the raw retirement snapshot, including any remaining resources.
    /// Use [`verify_resource_zero`] before replacing the owner.
    pub async fn shutdown(&self) -> Result<ResourceSnapshot, BlengError> {
        let owner = Arc::clone(&self.owner);
        self.owner
            .run_task(async move { owner.close().await.map(|()| owner.resource_counts()) })
            .await?
            .map_err(BlengError::from)
    }

    /// Waits for disposal and requires all native counters to be zero. `shutdown` still
    /// returns the raw receipt to callers that need to inspect a failed verification.
    pub async fn shutdown_checked(&self) -> Result<ResourceSnapshot, BlengError> {
        let counts = self.shutdown().await?;
        verify_resource_zero(&counts).map_err(|remaining| BlengError::Cleanup {
            error: BackendError::BackendCleanup {
                detail: format!("native resources remained after disposal: {remaining:?}"),
                platform_details: None,
            },
        })?;
        Ok(counts)
    }
}

#[cfg(test)]
#[path = "../tests/facade_tests.rs"]
mod tests;
