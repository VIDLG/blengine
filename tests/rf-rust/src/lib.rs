//! Direct Rust RF harness for `bleng::Bleng` + `nrfix`.
//!
//! Exercises the real Tokio-native `Bleng` engine directly in-process (no dashboard UI, no
//! Playwright, no Python subprocess glue) with profile-driven fixture inputs, compile-time checked
//! `nrfix` owner events, and strict `shutdown_checked()` resource-zero enforcement.

pub mod fixture;
pub mod profile;

use std::sync::Arc;
use std::time::Duration;

use bleng::lanes::{
    ConnectionEnd, ConnectionHandoff, ConnectionLane, GattSessionValidity, NotificationDelivery,
    NotificationEvent, ScanEvent,
};
use bleng::{BackendChoice, Bleng, BlengError, NotificationSubscription, ResourceSnapshot};
use bleng_core::{
    AdapterState, AdvertisementObservation, BleBackend, BluetoothUuid, BondState, ConnectionId,
    ConnectionPriority, DeviceQueryKind, DeviceRecord, GattCharacteristic, GattCharacteristicId,
    GattDatabase, GattDescriptor, GattDescriptorId, GattSessionId, MtuInfo,
    NotificationModeRequest, PeripheralId, PhyInfo, PhyPreference, ScanOptions, SubscriptionId,
    WriteType,
};
use thiserror::Error;

const DEFAULT_OP_TIMEOUT_MS: u64 = 15_000;

fn op_timeout_ms() -> u64 {
    std::env::var("BLENG_RF_OP_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .unwrap_or(DEFAULT_OP_TIMEOUT_MS)
}

#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("backend provider error: {0}")]
    Provider(#[from] bleng::ProviderError),
    #[error("bleng error: {0}")]
    Bleng(#[from] BlengError),
    #[error("lane error: {0}")]
    Lane(String),
    #[error("adapter did not reach PoweredOn (state={0:?})")]
    AdapterNotReady(AdapterState),
    #[error("peer not found within scan timeout")]
    PeerNotFound,
    #[error("UUID {0} not found in discovered GATT database")]
    UuidNotFound(String),
    #[error("fixture error: {0}")]
    Fixture(#[from] fixture::FixtureError),
    #[error("profile error: {0}")]
    Profile(#[from] profile::ProfileError),
    #[error("operation timed out")]
    Timeout,
}

pub type Result<T> = std::result::Result<T, HarnessError>;

/// Strongly typed Central driver wrapping one owned `Arc<Bleng>` instance.
pub struct CentralHarness {
    engine: Arc<Bleng>,
    op_timeout_ms: u64,
}

impl CentralHarness {
    /// Open an offline simulated `FakeBackend` engine (contract/harness tests only; never RF evidence).
    pub async fn open_in_memory() -> Result<Self> {
        Self::open_choice(BackendChoice::InMemory).await
    }

    /// Open the real CoreBluetooth `AppleBackend` on macOS (requires `--features apple-backend`).
    pub async fn open_apple() -> Result<Self> {
        Self::open_choice(BackendChoice::Apple).await
    }

    /// Open the real CoreBluetooth `AppleBackend` with a custom I/O watchdog timeout
    /// (requires `--features apple-backend` on Apple targets).
    pub async fn open_apple_with_io_timeout(io_timeout: Duration) -> Result<Self> {
        #[cfg(all(target_vendor = "apple", feature = "apple-backend"))]
        {
            let backend = bleng_backend_apple::AppleBackend::with_io_timeout(io_timeout)
                .map_err(|e| HarnessError::Lane(format!("apple backend init: {e:?}")))?;
            Self::open_with_backend(Arc::new(backend)).await
        }
        #[cfg(not(all(target_vendor = "apple", feature = "apple-backend")))]
        {
            let _ = io_timeout;
            Err(HarnessError::Lane(
                "open_apple_with_io_timeout requires Apple target with --features apple-backend"
                    .into(),
            ))
        }
    }

    /// Open a harness over an injected `BleBackend` (e.g., instrumented `FakeBackend` for cancellation tests).
    pub async fn open_with_backend(backend: Arc<dyn BleBackend>) -> Result<Self> {
        let (engine, snapshot) = Bleng::open(backend, Duration::from_secs(10)).await?;
        if snapshot.state != AdapterState::PoweredOn {
            let _ = engine.shutdown_checked().await;
            return Err(HarnessError::AdapterNotReady(snapshot.state));
        }
        Ok(Self {
            engine,
            op_timeout_ms: op_timeout_ms(),
        })
    }

    async fn open_choice(choice: BackendChoice) -> Result<Self> {
        let backend = bleng::provider::backend(choice)?;
        Self::open_with_backend(backend).await
    }

    pub fn engine(&self) -> &Arc<Bleng> {
        &self.engine
    }

    /// Scan until an advertisement matching optional `service_uuid` and `local_name` is observed, then stop scan cleanly.
    pub async fn scan_for(
        &self,
        service_uuid: Option<&str>,
        local_name: Option<&str>,
        timeout: Duration,
    ) -> Result<AdvertisementObservation> {
        let service_uuids = match service_uuid {
            Some(raw) => vec![
                BluetoothUuid::canonicalize(raw)
                    .ok_or_else(|| HarnessError::UuidNotFound(raw.to_owned()))?,
            ],
            None => Vec::new(),
        };
        let options = ScanOptions {
            service_uuids,
            allow_duplicates: true,
            ..Default::default()
        };
        let handoff = self
            .engine
            .begin_scan_lane(options)
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))?;
        let scan_id = handoff.operation.wait(self.op_timeout_ms).await?;
        let delivery = handoff.delivery;

        let found = match tokio::time::timeout(timeout, async {
            loop {
                let Ok(event) = delivery.next_event().await else {
                    return Err(HarnessError::PeerNotFound);
                };
                match event {
                    ScanEvent::Advertisement { advertisement: obs } => {
                        let name_ok = match local_name {
                            Some(expected) => obs.local_name.as_deref() == Some(expected),
                            None => true,
                        };
                        if name_ok {
                            return Ok(obs);
                        }
                    }
                    ScanEvent::Started { .. } => {}
                    ScanEvent::Stopped { .. } => return Err(HarnessError::PeerNotFound),
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(HarnessError::Timeout),
        };

        if let Ok(stop) = self.engine.begin_stop_scan(scan_id) {
            let _ = stop.wait(self.op_timeout_ms).await;
        }
        found
    }

    /// Start a connect operation and return its [`ConnectionHandoff`] immediately (for cancel tests).
    pub fn begin_connect(&self, peripheral: PeripheralId) -> Result<ConnectionHandoff> {
        self.engine
            .begin_connect_lane(peripheral, false)
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))
    }

    /// Start a standing auto-connect operation (`auto_connect = true`).
    pub fn begin_connect_auto(&self, peripheral: PeripheralId) -> Result<ConnectionHandoff> {
        self.engine
            .begin_connect_lane(peripheral, true)
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))
    }

    /// Adopt a platform peer identity directly (enables reconnect without scanning).
    pub async fn adopt_platform(&self, platform_id: impl Into<String>) -> Result<PeripheralId> {
        Ok(self
            .engine
            .begin_adopt_platform(platform_id.into())?
            .wait(self.op_timeout_ms)
            .await?)
    }

    /// Update connection priority (`High` / `Balanced` / `LowPower`).
    pub async fn set_connection_priority(
        &self,
        connection: ConnectionId,
        priority: ConnectionPriority,
    ) -> Result<()> {
        self.engine
            .begin_set_connection_priority(connection, priority)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    /// Connect to `peripheral` and return `(ConnectionId, ConnectionHandoff)`.
    pub async fn connect(
        &self,
        peripheral: PeripheralId,
    ) -> Result<(ConnectionId, ConnectionHandoff)> {
        let handoff = self.begin_connect(peripheral)?;
        let conn_id = handoff.operation.wait(self.op_timeout_ms).await?;
        Ok((conn_id, handoff))
    }

    /// Wait for the retained end of a connection on its [`ConnectionLane`].
    pub async fn wait_connection_ended(
        lane: &ConnectionLane,
        timeout: Duration,
    ) -> Result<ConnectionEnd> {
        tokio::time::timeout(timeout, lane.next_end())
            .await
            .map_err(|_| HarnessError::Timeout)?
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))
    }

    /// Wait for a [`GattSessionValidity`] token to observe invalidation.
    pub async fn wait_gatt_invalidated(
        validity: &GattSessionValidity,
        timeout: Duration,
    ) -> Result<()> {
        tokio::time::timeout(timeout, validity.invalidated())
            .await
            .map_err(|_| HarnessError::Timeout)
    }

    /// Discover the GATT database and retain its [`GattSessionValidity`] token.
    pub async fn discover_gatt_with_validity(
        &self,
        connection: ConnectionId,
    ) -> Result<(GattDatabase, GattSessionValidity)> {
        let handoff = self.engine.begin_discover_gatt_lane(connection)?;
        let db = handoff.operation.wait(self.op_timeout_ms).await?;
        Ok((db, handoff.validity))
    }

    pub async fn discover_gatt(&self, connection: ConnectionId) -> Result<GattDatabase> {
        Ok(self.discover_gatt_with_validity(connection).await?.0)
    }

    /// Locate a characteristic by canonical or short UUID inside a discovered [`GattDatabase`].
    pub fn find_characteristic<'a>(
        db: &'a GattDatabase,
        uuid: &str,
    ) -> Result<&'a GattCharacteristic> {
        let target = BluetoothUuid::canonicalize(uuid)
            .ok_or_else(|| HarnessError::UuidNotFound(uuid.to_owned()))?;
        db.services
            .iter()
            .flat_map(|s| s.characteristics.iter())
            .find(|c| c.uuid == target)
            .ok_or_else(|| HarnessError::UuidNotFound(uuid.to_owned()))
    }

    /// Locate a descriptor by canonical or short UUID inside a characteristic.
    pub fn find_descriptor<'a>(
        ch: &'a GattCharacteristic,
        uuid: &str,
    ) -> Result<&'a GattDescriptor> {
        let target = BluetoothUuid::canonicalize(uuid)
            .ok_or_else(|| HarnessError::UuidNotFound(uuid.to_owned()))?;
        ch.descriptors
            .iter()
            .find(|d| d.uuid == target)
            .ok_or_else(|| HarnessError::UuidNotFound(uuid.to_owned()))
    }

    pub async fn read(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
    ) -> Result<Vec<u8>> {
        Ok(self
            .engine
            .begin_read_characteristic(connection, session, characteristic)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn write(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        value: Vec<u8>,
        write_type: WriteType,
    ) -> Result<()> {
        self.engine
            .begin_write_characteristic(connection, session, characteristic, value, write_type)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    pub async fn read_descriptor(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
    ) -> Result<Vec<u8>> {
        Ok(self
            .engine
            .begin_read_descriptor(connection, session, characteristic, descriptor)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn write_descriptor(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
        value: Vec<u8>,
    ) -> Result<()> {
        self.engine
            .begin_write_descriptor(connection, session, characteristic, descriptor, value)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    pub async fn subscribe(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        mode: NotificationModeRequest,
    ) -> Result<(NotificationSubscription, Arc<NotificationDelivery>)> {
        let handoff = self
            .engine
            .begin_enable_notifications_lane(connection, session, characteristic, mode)
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))?;
        let sub = handoff.operation.wait(self.op_timeout_ms).await?;
        Ok((sub, handoff.delivery))
    }

    pub async fn unsubscribe(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        subscription: SubscriptionId,
    ) -> Result<()> {
        self.engine
            .begin_disable_notifications(connection, session, subscription)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    pub async fn next_notification(
        delivery: &NotificationDelivery,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        tokio::time::timeout(timeout, async {
            match delivery.next_event().await {
                Ok(NotificationEvent::Value { value }) => Ok(value),
                Ok(NotificationEvent::Ended(end)) => Err(HarnessError::Lane(format!(
                    "notification lane ended: {end:?}"
                ))),
                Err(err) => Err(HarnessError::Lane(format!(
                    "notification lane error: {err:?}"
                ))),
            }
        })
        .await
        .map_err(|_| HarnessError::Timeout)?
    }

    pub async fn query_mtu(&self, connection: ConnectionId) -> Result<MtuInfo> {
        Ok(self
            .engine
            .begin_query_mtu(connection)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn request_mtu(&self, connection: ConnectionId, mtu: u16) -> Result<MtuInfo> {
        Ok(self
            .engine
            .begin_request_mtu(connection, mtu)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn query_phy(&self, connection: ConnectionId) -> Result<PhyInfo> {
        Ok(self
            .engine
            .begin_query_phy(connection)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn request_phy(
        &self,
        connection: ConnectionId,
        preference: PhyPreference,
    ) -> Result<PhyInfo> {
        Ok(self
            .engine
            .begin_request_phy(connection, preference)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn read_rssi(&self, connection: ConnectionId) -> Result<i16> {
        Ok(self
            .engine
            .begin_read_rssi(connection)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn refresh_gatt_cache(&self, connection: ConnectionId) -> Result<()> {
        self.engine
            .begin_refresh_gatt_cache(connection)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    pub async fn query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
    ) -> Result<Vec<DeviceRecord>> {
        Ok(self
            .engine
            .begin_query_devices(kind, service_uuids)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn create_bond(&self, connection: ConnectionId) -> Result<BondState> {
        Ok(self
            .engine
            .begin_create_bond(connection, None)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn remove_bond(&self, connection: ConnectionId) -> Result<BondState> {
        Ok(self
            .engine
            .begin_remove_bond(connection)?
            .wait(self.op_timeout_ms)
            .await?)
    }

    pub async fn disconnect(&self, connection: ConnectionId) -> Result<()> {
        self.engine
            .begin_disconnect(connection)?
            .wait(self.op_timeout_ms)
            .await?;
        Ok(())
    }

    /// Shut down `Bleng` and strictly verify resource-zero cleanup.
    pub async fn shutdown_zero(self) -> Result<ResourceSnapshot> {
        Ok(self.engine.shutdown_checked().await?)
    }

    /// Collect every advertisement emitted within `window` under an optional `service_uuid` filter.
    pub async fn scan_collect(
        &self,
        service_uuid: Option<&str>,
        window: Duration,
    ) -> Result<Vec<AdvertisementObservation>> {
        let service_uuids = match service_uuid {
            Some(raw) => vec![
                BluetoothUuid::canonicalize(raw)
                    .ok_or_else(|| HarnessError::UuidNotFound(raw.to_owned()))?,
            ],
            None => Vec::new(),
        };
        let options = ScanOptions {
            service_uuids,
            allow_duplicates: false,
            ..Default::default()
        };
        let handoff = self
            .engine
            .begin_scan_lane(options)
            .map_err(|e| HarnessError::Lane(format!("{e:?}")))?;
        let scan_id = handoff.operation.wait(self.op_timeout_ms).await?;
        let delivery = handoff.delivery;
        let mut seen = Vec::new();
        let _ = tokio::time::timeout(window, async {
            while let Ok(event) = delivery.next_event().await {
                match event {
                    ScanEvent::Advertisement { advertisement } => seen.push(advertisement),
                    ScanEvent::Started { .. } => {}
                    ScanEvent::Stopped { .. } => break,
                }
            }
        })
        .await;
        if let Ok(stop) = self.engine.begin_stop_scan(scan_id) {
            let _ = stop.wait(self.op_timeout_ms).await;
        }
        Ok(seen)
    }
}

/// Asserts that `err` carries an ATT error matching `expected_att` in `platform_details.att_code`.
pub fn assert_att_error(err: &HarnessError, expected_att: u8, context: &str) {
    match err {
        HarnessError::Bleng(BlengError::Operation { error }) => {
            assert_eq!(
                error.platform_details.as_ref().and_then(|d| d.att_code),
                Some(i32::from(expected_att)),
                "{context}: expected ATT 0x{expected_att:02x} in platform_details, got: {error:?}"
            );
        }
        other => panic!("{context}: expected Operation ATT 0x{expected_att:02x}, got: {other:?}"),
    }
}

/// Asserts that a `BlengError` represents cancellation (either local `Cancelled` or backend
/// `Operation` with `BleErrorCategory::Cancelled`).
pub fn assert_bleng_cancelled(err: &BlengError, context: &str) {
    let ok = matches!(err, BlengError::Cancelled)
        || matches!(
            err,
            BlengError::Operation { error }
                if error.category == bleng_core::BleErrorCategory::Cancelled
        );
    assert!(ok, "{context}: expected Cancelled error, got: {err:?}");
}

/// Asserts that a `BlengError` represents `NotSupported`.
pub fn assert_bleng_not_supported(err: &BlengError, context: &str) {
    let ok = matches!(
        err,
        BlengError::DispatchRejected {
            error: bleng_core::CommandDispatchError::NotSupported { .. }
        }
    ) || matches!(
        err,
        BlengError::Operation { error }
            if error.category == bleng_core::BleErrorCategory::NotSupported
    );
    assert!(ok, "{context}: expected NotSupported error, got: {err:?}");
}

/// Asserts that a `HarnessError` is a timeout.
pub fn assert_timeout(err: &HarnessError, context: &str) {
    assert!(
        matches!(
            err,
            HarnessError::Timeout | HarnessError::Bleng(BlengError::Timeout)
        ),
        "{context}: expected Timeout error, got: {err:?}"
    );
}

/// Asserts that a `HarnessError` reflects a characteristic/link conflict (`Busy` or `InvalidState`).
pub fn assert_conflict_or_busy(err: &HarnessError, context: &str) {
    let ok = matches!(
        err,
        HarnessError::Bleng(
            BlengError::Busy { .. }
                | BlengError::DispatchRejected {
                    error: bleng_core::CommandDispatchError::InvalidState { .. }
                }
        )
    );
    assert!(
        ok,
        "{context}: expected Busy/InvalidState conflict, got: {err:?}"
    );
}

/// Asserts that a `HarnessError` reflects a retired/disconnected link or invalidated GATT session.
pub fn assert_disconnected_or_invalidated(err: &HarnessError, context: &str) {
    let ok = matches!(
        err,
        HarnessError::Bleng(
            BlengError::Disconnected
                | BlengError::NotReady { .. }
                | BlengError::DispatchRejected {
                    error: bleng_core::CommandDispatchError::InvalidState { .. }
                }
        )
    ) || matches!(
        err,
        HarnessError::Bleng(BlengError::Operation { error })
            if matches!(
                error.category,
                bleng_core::BleErrorCategory::Connection
                    | bleng_core::BleErrorCategory::Gatt
                    | bleng_core::BleErrorCategory::InvalidState
            )
    );
    assert!(
        ok,
        "{context}: expected Disconnected/NotReady/Invalidated error, got: {err:?}"
    );
}

/// Asserts that a `HarnessError` is a typed backend operation failure (not a timeout or closed error).
pub fn assert_operation_error(err: &HarnessError, context: &str) {
    assert!(
        matches!(err, HarnessError::Bleng(BlengError::Operation { .. })),
        "{context}: expected Operation failure, got: {err:?}"
    );
}
