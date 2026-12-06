//! Bounded scan capability, single/batched advertisement observation stream, stop receipt,
//! and [`CentralPeripheral`].

use std::sync::{Arc, OnceLock, Weak};

use bleng::failure::scan_delivery_failure;
use bleng::lanes::{LaneSubmissionError, ScanDelivery, ScanDeliveryError, ScanEvent, ScanHandoff};
use bleng::{BlengError, CancelOutcome, StartScanOperation, StopScanOperation};
use bleng_core::{
    AdvertisementObservation, BluetoothUuid, CommandDispatchError, FailureDomain, ManufacturerData,
    OperationFailure, PeripheralId, ScanOptions, ScanSessionId, ScanStopReason, ScanStopResult,
    ServiceData,
};

use crate::central::Central;
use crate::failure::{
    BlengFfiError, ble_failure, bleng_failure, cancel_op, validate_timeout, wait_unit,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScanSessionError {
    #[error("scan delivery failed: {error}")]
    Delivery { error: ScanDeliveryError },
    #[error("scan operation failed: {error}")]
    Operation { error: BlengError },
    #[error("scan observation failed: {error}")]
    Observation { error: BlengError },
}

fn scan_submission_failure(error: LaneSubmissionError) -> OperationFailure {
    match error {
        LaneSubmissionError::OwnerRetired => scan_delivery_failure(ScanDeliveryError::OwnerRetired),
        LaneSubmissionError::Unavailable => scan_delivery_failure(ScanDeliveryError::Unavailable),
        other => OperationFailure::from(other),
    }
}

fn session_failure(error: ScanSessionError) -> OperationFailure {
    match error {
        ScanSessionError::Operation { error } => bleng_failure(FailureDomain::Operation, error),
        ScanSessionError::Observation { error } => bleng_failure(FailureDomain::Observation, error),
        ScanSessionError::Delivery { error } => scan_delivery_failure(error),
    }
}

fn rejected_scan_options(error: CommandDispatchError) -> Box<OperationFailure> {
    let detail = match error {
        CommandDispatchError::InvalidRequest { detail } => detail,
        other => other.to_string(),
    };
    Box::new(OperationFailure::input("invalid_scan_options", &detail))
}

/// Read-only native diagnostics. These counts do not establish native scan stop/resource-zero.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignScanDeliverySnapshot {
    pub queued_advertisements: u64,
    pub queued_bytes: u64,
    pub queued_stop_bytes: u64,
    pub pull_pending: bool,
}

#[derive(Clone, uniffi::Record)]
pub struct ForeignScanAdvertisement {
    pub peripheral: Arc<CentralPeripheral>,
    pub local_name: Option<String>,
    pub advertised_services: Vec<BluetoothUuid>,
    pub manufacturer_data: Vec<ManufacturerData>,
    pub service_data: Vec<ServiceData>,
    pub rssi: Option<i16>,
    pub connectable: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignScanEndReason {
    Requested,
    SystemSuspended,
    Failed,
    OwnerClosed,
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignScanEnd {
    pub reason: ForeignScanEndReason,
    pub failure: Option<OperationFailure>,
}

/// One settled scan observation: either an advertisement or the end of the scan stream.
#[derive(Clone, uniffi::Enum)]
pub enum ForeignScanObservation {
    Advertisement {
        advertisement: ForeignScanAdvertisement,
    },
    Ended {
        end: ForeignScanEnd,
    },
}

/// One batched scan pull: advertisements in arrival order, then at most one terminal end.
#[derive(Clone, uniffi::Record)]
pub struct ForeignScanBatch {
    pub advertisements: Vec<ForeignScanAdvertisement>,
    pub ended: Option<ForeignScanEnd>,
}

/// Upper bound one batched scan pull may carry, whatever the caller asks for.
const MAX_SCAN_BATCH: u32 = 256;

/// A fixed owner-scoped capability, not a native handle or a strong owner reference.
#[derive(uniffi::Object)]
pub struct CentralPeripheral {
    pub(crate) central: Weak<Central>,
    pub(crate) owner_id: u64,
    pub(crate) id: PeripheralId,
    pub(crate) local_name: Option<String>,
}

#[uniffi::export]
impl CentralPeripheral {
    pub fn same_peripheral(&self, other: Arc<Self>) -> bool {
        self.owner_id == other.owner_id && self.id == other.id
    }

    pub fn key(&self) -> String {
        self.id.value.to_string()
    }

    pub fn local_name(&self) -> Option<String> {
        self.local_name.clone()
    }
}

/// Original start control/result and a bounded observation stream for one central.
#[derive(uniffi::Object)]
pub struct CentralScan {
    central: Weak<Central>,
    owner_id: u64,
    operation: Arc<StartScanOperation>,
    delivery: Arc<ScanDelivery>,
    confirmed_scan: OnceLock<ScanSessionId>,
}

impl CentralScan {
    pub(crate) fn new(central: &Arc<Central>, handoff: ScanHandoff) -> Arc<Self> {
        Arc::new(Self {
            central: Arc::downgrade(central),
            owner_id: central.owner_id(),
            operation: handoff.operation,
            delivery: handoff.delivery,
            confirmed_scan: OnceLock::new(),
        })
    }

    pub(crate) async fn wait_until_started(&self, timeout_ms: u64) -> Result<(), ScanSessionError> {
        match self.operation.wait(timeout_ms).await {
            Ok(scan_id) => {
                let _ = self.confirmed_scan.set(scan_id);
                Ok(())
            }
            Err(error) => Err(ScanSessionError::Operation { error }),
        }
    }

    pub(crate) async fn cancel_start_inner(&self) -> Result<CancelOutcome, ScanSessionError> {
        self.operation
            .cancel()
            .await
            .map_err(|error| ScanSessionError::Operation { error })
    }

    pub(crate) async fn next_event(&self, timeout_ms: u64) -> Result<ScanEvent, ScanSessionError> {
        let delivery = Arc::clone(&self.delivery);
        self.operation
            .observe_with_timeout(timeout_ms, async move { delivery.next_event().await })
            .await
            .map_err(|error| ScanSessionError::Observation { error })?
            .map_err(|error| ScanSessionError::Delivery { error })
    }

    async fn next_events_inner(
        &self,
        max: usize,
        timeout_ms: u64,
    ) -> Result<Vec<ScanEvent>, ScanSessionError> {
        let delivery = Arc::clone(&self.delivery);
        self.operation
            .observe_with_timeout(timeout_ms, async move { delivery.next_events(max).await })
            .await
            .map_err(|error| ScanSessionError::Observation { error })?
            .map_err(|error| ScanSessionError::Delivery { error })
    }

    fn project_advertisement(
        &self,
        advertisement: AdvertisementObservation,
    ) -> ForeignScanAdvertisement {
        ForeignScanAdvertisement {
            peripheral: Arc::new(CentralPeripheral {
                central: self.central.clone(),
                owner_id: self.owner_id,
                id: advertisement.peripheral_id,
                local_name: advertisement.local_name.clone(),
            }),
            local_name: advertisement.local_name,
            advertised_services: advertisement.advertised_services,
            manufacturer_data: advertisement.manufacturer_data,
            service_data: advertisement.service_data,
            rssi: advertisement.rssi,
            connectable: advertisement.connectable,
        }
    }

    fn project_stop_end(result: ScanStopResult) -> ForeignScanEnd {
        match result {
            ScanStopResult::Ok { reason } => ForeignScanEnd {
                reason: match reason {
                    ScanStopReason::Requested { .. } => ForeignScanEndReason::Requested,
                    ScanStopReason::SystemSuspended => ForeignScanEndReason::SystemSuspended,
                },
                failure: None,
            },
            ScanStopResult::Err { error } => ForeignScanEnd {
                reason: ForeignScanEndReason::Failed,
                failure: Some(ble_failure(FailureDomain::Operation, "ble", error)),
            },
        }
    }

    fn project_session_error(error: ScanSessionError) -> Result<ForeignScanEnd, BlengFfiError> {
        match error {
            ScanSessionError::Delivery {
                error: ScanDeliveryError::OwnerRetired,
            } => Ok(ForeignScanEnd {
                reason: ForeignScanEndReason::OwnerClosed,
                failure: None,
            }),
            ScanSessionError::Delivery {
                error:
                    ScanDeliveryError::AdvertisementOverflow
                    | ScanDeliveryError::ByteOverflow
                    | ScanDeliveryError::StopDataOverflow
                    | ScanDeliveryError::PendingEventOverflow,
            } => Ok(ForeignScanEnd {
                reason: ForeignScanEndReason::Overflow,
                failure: None,
            }),
            other => Err(BlengFfiError::from(session_failure(other))),
        }
    }

    pub(crate) fn begin_stop_inner(&self) -> Result<Arc<StopScanOperation>, Box<OperationFailure>> {
        let central = self
            .central
            .upgrade()
            .ok_or_else(|| Box::new(scan_delivery_failure(ScanDeliveryError::OwnerRetired)))?;
        central.submit(|bleng| {
            let scan_id = self
                .confirmed_scan
                .get()
                .copied()
                .or_else(|| self.delivery.observed_scan_id())
                .ok_or_else(|| {
                    Box::new(OperationFailure::new(
                        FailureDomain::Submission,
                        "scan.start_not_observed",
                        "no scan identity has been confirmed or observed",
                    ))
                })?;
            bleng
                .begin_stop_scan(scan_id)
                .map_err(|error| Box::new(bleng_failure(FailureDomain::Submission, error)))
        })
    }
}

impl Drop for CentralScan {
    fn drop(&mut self) {
        self.delivery.detach();
    }
}

#[derive(uniffi::Object)]
pub struct CentralScanStop {
    operation: Arc<StopScanOperation>,
}

#[uniffi::export]
impl CentralScanStop {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_unit(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl Central {
    pub fn begin_scan(
        self: Arc<Self>,
        options: ScanOptions,
    ) -> Result<Arc<CentralScan>, BlengFfiError> {
        let handoff = self.submit(|bleng| -> Result<_, Box<OperationFailure>> {
            let options = options.validated().map_err(rejected_scan_options)?;
            bleng
                .begin_scan_lane(options)
                .map_err(|error| Box::new(scan_submission_failure(error)))
        })?;
        Ok(CentralScan::new(&self, handoff))
    }
}

#[uniffi::export]
impl CentralScan {
    /// Ends observation only and releases its slot; the first failure remains observable.
    pub fn detach(&self) {
        self.delivery.detach();
    }

    /// Whether this lane has observed a confirmed start that has not ended.
    pub fn is_scanning(&self) -> bool {
        self.delivery.is_scanning()
    }

    pub fn observation_snapshot(&self) -> ForeignScanDeliverySnapshot {
        let snapshot = self.delivery.snapshot();
        ForeignScanDeliverySnapshot {
            queued_advertisements: snapshot.queued_advertisements as u64,
            queued_bytes: snapshot.queued_bytes as u64,
            queued_stop_bytes: snapshot.queued_stop_bytes as u64,
            pull_pending: snapshot.pull_pending,
        }
    }

    pub async fn wait_started(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        self.wait_until_started(timeout_ms)
            .await
            .map_err(|error| BlengFfiError::from(session_failure(error)))
    }

    pub async fn cancel_start(&self) -> Result<CancelOutcome, BlengFfiError> {
        self.cancel_start_inner()
            .await
            .map_err(|error| BlengFfiError::from(session_failure(error)))
    }

    pub async fn next_observation(
        &self,
        timeout_ms: u32,
    ) -> Result<ForeignScanObservation, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        match self.next_event(timeout_ms).await {
            Ok(ScanEvent::Advertisement { advertisement }) => {
                Ok(ForeignScanObservation::Advertisement {
                    advertisement: self.project_advertisement(advertisement),
                })
            }
            Ok(ScanEvent::Stopped { result, .. }) => Ok(ForeignScanObservation::Ended {
                end: Self::project_stop_end(result),
            }),
            Ok(ScanEvent::Started { .. }) => Err(BlengFfiError::from(OperationFailure::new(
                FailureDomain::Delivery,
                "delivery.unexpected_started",
                "unexpected scan start observation",
            ))),
            Err(error) => Ok(ForeignScanObservation::Ended {
                end: Self::project_session_error(error)?,
            }),
        }
    }

    /// Batched pull: waits up to `timeout_ms` for the first item, then drains up to `max_items`
    /// (clamped to 1..=256) already-buffered advertisements in one crossing.
    pub async fn next_observations(
        &self,
        max_items: u32,
        timeout_ms: u32,
    ) -> Result<ForeignScanBatch, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let max = max_items.clamp(1, MAX_SCAN_BATCH) as usize;
        match self.next_events_inner(max, timeout_ms).await {
            Ok(events) => {
                let mut batch = ForeignScanBatch {
                    advertisements: Vec::with_capacity(events.len()),
                    ended: None,
                };
                for event in events {
                    match event {
                        ScanEvent::Advertisement { advertisement } => batch
                            .advertisements
                            .push(self.project_advertisement(advertisement)),
                        ScanEvent::Stopped { result, .. } => {
                            batch.ended = Some(Self::project_stop_end(result));
                        }
                        ScanEvent::Started { .. } => {
                            return Err(BlengFfiError::from(OperationFailure::new(
                                FailureDomain::Delivery,
                                "delivery.unexpected_started",
                                "unexpected scan start observation",
                            )));
                        }
                    }
                }
                Ok(batch)
            }
            Err(error) => Ok(ForeignScanBatch {
                advertisements: Vec::new(),
                ended: Some(Self::project_session_error(error)?),
            }),
        }
    }

    pub fn begin_stop(&self) -> Result<Arc<CentralScanStop>, BlengFfiError> {
        let operation = self.begin_stop_inner()?;
        Ok(Arc::new(CentralScanStop { operation }))
    }
}

#[cfg(test)]
#[path = "../tests/scan_view.rs"]
mod tests;
