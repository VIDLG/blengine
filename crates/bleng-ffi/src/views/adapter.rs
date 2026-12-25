//! Adapter state stream, device inventory, and identity adoption on [`Central`].

use std::sync::{Arc, Weak};

use bleng::failure::{adapter_delivery_failure, adapter_submission_failure};
use bleng::lanes::{AdapterDelivery, StreamDeliveryError};
use bleng::{AdoptPlatformOperation, Bleng, QueryDevicesOperation};
use bleng_core::{
    AdapterSnapshot, BluetoothUuid, CancelOutcome, DeviceQueryKind, DeviceRecord, FailureDomain,
    OperationFailure, PeripheralId, parse_canonical_u64,
};

use crate::central::Central;
use crate::failure::{BlengFfiError, bleng_failure, cancel_op, validate_timeout, wait_value};
use crate::views::scan::CentralPeripheral;

/// Why an adapter or companion-presence observation stream ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignStreamEndReason {
    /// The engine was retired. This ends *observation*; it is not a claim about the radio/association.
    OwnerClosed,
    /// The endpoint was detached. The stream keeps running for any other observer.
    Detached,
}

/// One settled adapter observation: either a snapshot or the end of observation.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignAdapterObservation {
    Snapshot { snapshot: AdapterSnapshot },
    Ended { reason: ForeignStreamEndReason },
}

/// Rust-created, owner-bound adapter observation capability.
#[derive(uniffi::Object)]
pub struct CentralAdapterObservation {
    // Weak reference so an idle observer never pins `Bleng` alive or defeats `Bleng::drop()`.
    bleng: Weak<Bleng>,
    delivery: Arc<AdapterDelivery>,
}

impl Drop for CentralAdapterObservation {
    fn drop(&mut self) {
        self.delivery.detach();
    }
}

/// Shared pull loop for weak-owner observation streams (`CentralAdapterObservation` and
/// `CentralCompanionPresenceObservation`).
pub(crate) async fn pull_observation<T, Out, Fut>(
    bleng: &Weak<Bleng>,
    timeout_ms: u64,
    next: Fut,
    on_item: impl FnOnce(T) -> Out,
    on_ended: impl FnOnce(ForeignStreamEndReason) -> Out,
    on_delivery_error: impl FnOnce(StreamDeliveryError) -> OperationFailure,
) -> Result<Out, BlengFfiError>
where
    T: Send + 'static,
    Fut: std::future::Future<Output = Result<T, StreamDeliveryError>> + Send + 'static,
{
    // Drop the upgraded `Arc<Bleng>` before `.await` so a pending observer never pins `Bleng`
    // alive across a long timeout or prevents `Bleng::drop()` from retiring the owner.
    type ObservationOutcome<T> = Result<Result<T, StreamDeliveryError>, bleng::BlengError>;
    type ObservationFuture<T> =
        std::pin::Pin<Box<dyn std::future::Future<Output = ObservationOutcome<T>> + Send>>;

    let fut: ObservationFuture<T> = match bleng.upgrade() {
        Some(owner) => Box::pin(owner.observe_with_timeout(timeout_ms, next)),
        None => Box::pin(async move { Ok(next.await) }),
    };
    let outcome = fut.await;
    match outcome {
        Ok(Ok(item)) => Ok(on_item(item)),
        Ok(Err(StreamDeliveryError::OwnerRetired)) => {
            Ok(on_ended(ForeignStreamEndReason::OwnerClosed))
        }
        Ok(Err(StreamDeliveryError::Detached)) => Ok(on_ended(ForeignStreamEndReason::Detached)),
        Ok(Err(other)) => Err(BlengFfiError::from(on_delivery_error(other))),
        Err(error) => Err(BlengFfiError::from(bleng_failure(
            FailureDomain::Observation,
            error,
        ))),
    }
}

#[uniffi::export]
impl CentralAdapterObservation {
    /// Ends observation only. The adapter, the engine, and every other observer are untouched.
    pub fn detach(&self) {
        self.delivery.detach();
    }

    /// At most one pending pull. A deadline is the caller's bound and does not end the stream.
    pub async fn next_observation(
        &self,
        timeout_ms: u32,
    ) -> Result<ForeignAdapterObservation, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let delivery = Arc::clone(&self.delivery);
        pull_observation(
            &self.bleng,
            timeout_ms,
            async move { delivery.next_event().await },
            |snapshot| ForeignAdapterObservation::Snapshot { snapshot },
            |reason| ForeignAdapterObservation::Ended { reason },
            adapter_delivery_failure,
        )
        .await
    }
}

/// One read-only system inventory query.
#[derive(uniffi::Object)]
pub struct CentralDeviceQuery {
    operation: Arc<QueryDevicesOperation>,
}

/// One platform-identity resolution; its answer is a peripheral capability, not a link.
#[derive(uniffi::Object)]
pub struct CentralPlatformAdoption {
    central: Weak<Central>,
    owner_id: u64,
    operation: Arc<AdoptPlatformOperation>,
}

#[uniffi::export]
impl Central {
    /// Opens one adapter-state observation for this central.
    pub fn begin_observe_adapter(&self) -> Result<Arc<CentralAdapterObservation>, BlengFfiError> {
        let (bleng, delivery) = self.submit(|bleng| {
            bleng
                .observe_adapter()
                .map(|delivery| (Arc::downgrade(bleng), delivery))
                .map_err(|error| Box::new(adapter_submission_failure(error)))
        })?;
        Ok(Arc::new(CentralAdapterObservation { bleng, delivery }))
    }

    pub fn begin_query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
    ) -> Result<Arc<CentralDeviceQuery>, BlengFfiError> {
        if service_uuids.len() > bleng_core::MAX_SERVICE_UUIDS {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_id",
                format!(
                    "service_uuids exceeds {} entries",
                    bleng_core::MAX_SERVICE_UUIDS
                ),
            )));
        }
        let canonical = service_uuids
            .iter()
            .map(|uuid| {
                BluetoothUuid::canonicalize(&uuid.value).ok_or_else(|| {
                    BlengFfiError::from(OperationFailure::input(
                        "invalid_id",
                        format!("`{}` is not a valid Bluetooth UUID", uuid.value),
                    ))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let operation = self.submit(|bleng| bleng.begin_query_devices(kind, canonical))?;
        Ok(Arc::new(CentralDeviceQuery { operation }))
    }

    pub fn begin_adopt_platform(
        self: Arc<Self>,
        platform_id: String,
    ) -> Result<Arc<CentralPlatformAdoption>, BlengFfiError> {
        let trimmed = platform_id.trim();
        if trimmed.is_empty() {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_platform_id",
                "the platform identity is empty",
            )));
        }
        if trimmed.len() > bleng_core::MAX_PLATFORM_ID_BYTES {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_platform_id",
                format!(
                    "the platform identity exceeds {} UTF-8 bytes",
                    bleng_core::MAX_PLATFORM_ID_BYTES
                ),
            )));
        }
        let owner_id = self.owner_id();
        let operation = self.submit(|bleng| bleng.begin_adopt_platform(platform_id))?;
        Ok(Arc::new(CentralPlatformAdoption {
            central: Arc::downgrade(&self),
            owner_id,
            operation,
        }))
    }

    /// Adopts one canonical decimal inventory key as a peripheral capability.
    pub fn adopt_peripheral(
        self: Arc<Self>,
        key: String,
    ) -> Result<Arc<CentralPeripheral>, BlengFfiError> {
        let value = self.submit(|_| {
            parse_canonical_u64(&key).ok_or_else(|| {
                OperationFailure::input(
                    "invalid_peripheral_key",
                    "the inventory key is not a valid owner-scoped identity",
                )
            })
        })?;
        Ok(Arc::new(CentralPeripheral {
            owner_id: self.owner_id(),
            central: Arc::downgrade(&self),
            id: PeripheralId { value },
            local_name: None,
        }))
    }
}

#[uniffi::export]
impl CentralDeviceQuery {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Vec<DeviceRecord>, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralPlatformAdoption {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Arc<CentralPeripheral>, BlengFfiError> {
        let id = wait_value(&self.operation, timeout_ms).await?;
        Ok(Arc::new(CentralPeripheral {
            owner_id: self.owner_id,
            central: self.central.clone(),
            id,
            local_name: None,
        }))
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}
