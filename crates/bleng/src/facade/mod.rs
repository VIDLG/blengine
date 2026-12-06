//! Caller-facing BLeng capability facade and private-runtime boundary.
//!
//! Every BLE command enters through one canonical two-phase boundary: synchronous bounded
//! submission (`begin_*` -> [`Operation<T>`]) followed by asynchronous `wait(timeout_ms)` and
//! independent `cancel()`. Dropping a handle retires caller delivery without implying native
//! rollback.

use std::{future::Future, sync::Arc, time::Duration};

use bleng_core::{
    AdapterSnapshot, BackendCapabilities, BleBackend, BluetoothUuid, BondState, CommandId,
    ConnectionId, ConnectionPriority, DeviceQueryKind, GattCharacteristicId, GattDescriptorId,
    GattSessionId, NotificationModeRequest, OperationKind, PeripheralId, ScanOptions,
    ScanSessionId, SubscriptionId, WriteType,
};
use tokio::{sync::watch, time::Instant};

use super::{
    cleanup::ResourceSnapshot,
    error::BlengError,
    lanes::{
        AdapterDelivery, BondHandoff, CompanionPresenceDelivery, ConnectionHandoff,
        LaneSubmissionError, NotificationHandoff, NotificationSource, ScanHandoff,
    },
    runtime,
};

mod operations;

use operations::cancel_outcome;
pub use operations::{
    AdoptPlatformOperation, BondOperation, CancelHandle, CancelOutcome, ConnectOperation,
    DisableNotificationsOperation, DisconnectOperation, DiscoverGattOperation,
    EnableNotificationsOperation, InitializeOperation, MtuOperation, NotificationSubscription,
    Operation, QueryDevicesOperation, ReadDescriptorOperation, ReadOperation, ReadRssiOperation,
    RefreshGattCacheOperation, SetConnectionPriorityOperation, StartScanOperation,
    StopScanOperation, WriteDescriptorOperation, WriteOperation,
};

const MAX_TIMEOUT_MS: u64 = 86_400_000;

fn validate_timeout(milliseconds: u64) -> Result<Duration, BlengError> {
    if !(1..=MAX_TIMEOUT_MS).contains(&milliseconds) {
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
    owner
        .run_task(async move {
            tokio::time::timeout_at(deadline, future)
                .await
                .map_err(|_| BlengError::Timeout)
        })
        .await?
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
        let handoff = self.owner.submit_operation(make_message)?;
        Ok(Arc::new(Operation::new(
            Arc::clone(&self.owner),
            kind,
            handoff,
        )))
    }

    fn begin_op_with_target<M: runtime::OperationSpec, K>(
        &self,
        kind: K,
        attach: &mut dyn FnMut(CommandId) -> std::sync::Weak<dyn runtime::StartFailureTarget>,
        make_message: impl FnOnce(runtime::OperationSubmission<M::Resource>) -> M,
    ) -> Result<Arc<Operation<M::Output, K>>, BlengError> {
        let handoff = self
            .owner
            .submit_operation_with_start_target(Some(attach), make_message)?;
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
        let timeout_ms = u64::try_from(init_timeout.as_millis()).unwrap_or(u64::MAX);
        let _ = validate_timeout(timeout_ms)?;
        let bleng = Self::new()?;
        if let Err(error) = bleng.assemble_backend(backend).await {
            let _ = bleng.shutdown().await;
            return Err(error);
        }
        let result = async { bleng.begin_initialize()?.wait(timeout_ms).await }.await;
        match result {
            Ok(snapshot) => Ok((bleng, snapshot)),
            Err(error) => {
                let _ = bleng.shutdown().await;
                Err(error)
            }
        }
    }

    /// Runs one bounded observation on this owner's single runtime.
    pub async fn observe_with_timeout<T: Send + 'static>(
        &self,
        timeout_ms: u64,
        observation: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, BlengError> {
        run_with_deadline(&self.owner, timeout_ms, observation).await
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
        self.owner.observations().submit_scan(|attach| {
            self.begin_op_with_target(OperationKind::ScanStart, attach, |submission| {
                runtime::BeginScan {
                    submission,
                    options,
                }
            })
        })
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
                self.begin_op_with_target(OperationKind::Subscribe, attach, |submission| {
                    runtime::BeginEnableNotifications {
                        submission,
                        connection,
                        session,
                        characteristic,
                        mode,
                    }
                })
            })
    }

    pub fn begin_create_bond_lane(
        &self,
        connection: ConnectionId,
        pin: Option<String>,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.owner
            .observations()
            .submit_bond(connection, BondState::Bonded, |attach| {
                self.begin_op_with_target(OperationKind::Bond, attach, |submission| {
                    runtime::BeginBond {
                        submission,
                        connection,
                        action: runtime::BondAction::Create { pin },
                    }
                })
            })
    }

    pub fn begin_remove_bond_lane(
        &self,
        connection: ConnectionId,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.owner
            .observations()
            .submit_bond(connection, BondState::None, |attach| {
                self.begin_op_with_target(OperationKind::Bond, attach, |submission| {
                    runtime::BeginBond {
                        submission,
                        connection,
                        action: runtime::BondAction::Remove,
                    }
                })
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
        self.begin_op(OperationKind::ScanStart, |submission| runtime::BeginScan {
            submission,
            options,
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
        self.begin_op(OperationKind::DiscoverGatt, |submission| {
            runtime::BeginDiscoverGatt {
                submission,
                connection,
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
        self.begin_op(OperationKind::Subscribe, |submission| {
            runtime::BeginEnableNotifications {
                submission,
                connection,
                session,
                characteristic,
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
        self.begin_op(OperationKind::Mtu, |submission| runtime::BeginMtu {
            submission,
            connection,
            request: Some(mtu),
        })
    }

    pub fn begin_query_mtu(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<MtuOperation>, BlengError> {
        self.begin_op(OperationKind::Mtu, |submission| runtime::BeginMtu {
            submission,
            connection,
            request: None,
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
        self.begin_op(OperationKind::Bond, |submission| runtime::BeginBond {
            submission,
            connection,
            action: runtime::BondAction::Create { pin },
        })
    }

    pub fn begin_remove_bond(
        &self,
        connection: ConnectionId,
    ) -> Result<Arc<BondOperation>, BlengError> {
        self.begin_op(OperationKind::Bond, |submission| runtime::BeginBond {
            submission,
            connection,
            action: runtime::BondAction::Remove,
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

    pub async fn shutdown(&self) -> Result<ResourceSnapshot, BlengError> {
        let owner = Arc::clone(&self.owner);
        self.owner
            .run_task(async move { owner.close().await.map(|()| owner.resource_counts()) })
            .await?
            .map_err(BlengError::from)
    }
}

#[cfg(test)]
#[path = "../tests/facade_tests.rs"]
mod tests;
