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
    bleng: Arc<Bleng>,
    delivery: Arc<AdapterDelivery>,
}

impl Drop for CentralAdapterObservation {
    fn drop(&mut self) {
        self.delivery.detach();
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
        match self
            .bleng
            .observe_with_timeout(timeout_ms, async move { delivery.next_event().await })
            .await
        {
            Ok(Ok(snapshot)) => Ok(ForeignAdapterObservation::Snapshot { snapshot }),
            Ok(Err(StreamDeliveryError::OwnerRetired)) => Ok(ForeignAdapterObservation::Ended {
                reason: ForeignStreamEndReason::OwnerClosed,
            }),
            Ok(Err(StreamDeliveryError::Detached)) => Ok(ForeignAdapterObservation::Ended {
                reason: ForeignStreamEndReason::Detached,
            }),
            Ok(Err(other)) => Err(BlengFfiError::from(adapter_delivery_failure(other))),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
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
                .map(|delivery| (Arc::clone(bleng), delivery))
                .map_err(|error| Box::new(adapter_submission_failure(error)))
        })?;
        Ok(Arc::new(CentralAdapterObservation { bleng, delivery }))
    }

    pub fn begin_query_devices(
        &self,
        kind: DeviceQueryKind,
        service_uuids: Vec<BluetoothUuid>,
    ) -> Result<Arc<CentralDeviceQuery>, BlengFfiError> {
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
        if platform_id.trim().is_empty() {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_platform_id",
                "the platform identity is empty",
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
