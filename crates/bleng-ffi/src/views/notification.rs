//! Characteristic notification/indication subscription, single/batched pulls, cancel, and disable.

use std::sync::{Arc, OnceLock};

use bleng::failure::notification_delivery_failure;
use bleng::lanes::{NotificationDelivery, NotificationDeliveryError, NotificationEvent};
use bleng::{DisableNotificationsOperation, EnableNotificationsOperation};
use bleng_core::{
    CancelOutcome, FailureDomain, GattCharacteristicId, NotificationEndReason, NotificationMode,
    NotificationModeRequest, OperationFailure, SubscriptionId,
};

use crate::failure::{
    BlengFfiError, bleng_failure, cancel_op, validate_timeout, wait_unit, wait_value,
};
use crate::views::GattBinding;
use crate::views::gatt::CentralGattSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignNotificationEndReason {
    Disabled,
    ConnectionClosed,
    OwnerClosed,
    Overflow,
    /// The peer's GATT database changed under this subscription's session; rediscover.
    GattInvalidated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignNotificationDeliverySnapshot {
    pub queued_values: u64,
    pub queued_bytes: u64,
    pub bound: bool,
    pub pull_pending: bool,
}

/// One settled notification observation: either a payload or the end of delivery.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignNotificationObservation {
    Value {
        value: Vec<u8>,
    },
    Ended {
        reason: ForeignNotificationEndReason,
    },
}

/// One batched pull: values in arrival order, then at most one terminal reason.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignNotificationBatch {
    pub values: Vec<Vec<u8>>,
    pub ended: Option<ForeignNotificationEndReason>,
}

/// The upper bound one batched pull may carry, whatever the caller asks for.
const MAX_NOTIFICATION_BATCH: u32 = 256;

fn end_reason(reason: NotificationEndReason) -> ForeignNotificationEndReason {
    match reason {
        NotificationEndReason::Disabled => ForeignNotificationEndReason::Disabled,
        NotificationEndReason::ConnectionClosed => ForeignNotificationEndReason::ConnectionClosed,
        NotificationEndReason::GattInvalidated => ForeignNotificationEndReason::GattInvalidated,
        NotificationEndReason::OwnerClosed => ForeignNotificationEndReason::OwnerClosed,
    }
}

/// Projects a delivery failure: owner retirement and overflow are *ends* on this surface;
/// everything else is a typed [`BlengFfiError`].
fn delivery_error_outcome(
    error: NotificationDeliveryError,
) -> Result<ForeignNotificationEndReason, BlengFfiError> {
    match error {
        NotificationDeliveryError::OwnerRetired => Ok(ForeignNotificationEndReason::OwnerClosed),
        NotificationDeliveryError::ValueOverflow | NotificationDeliveryError::ByteOverflow => {
            Ok(ForeignNotificationEndReason::Overflow)
        }
        other => Err(BlengFfiError::from(notification_delivery_failure(other))),
    }
}

#[derive(uniffi::Object)]
pub struct CentralNotifications {
    binding: GattBinding,
    enable: Arc<EnableNotificationsOperation>,
    delivery: Arc<NotificationDelivery>,
    confirmed_subscription: OnceLock<SubscriptionId>,
}

impl Drop for CentralNotifications {
    fn drop(&mut self) {
        self.delivery.detach();
    }
}

#[derive(uniffi::Object)]
pub struct CentralNotificationDisable {
    operation: Arc<DisableNotificationsOperation>,
}

#[uniffi::export]
impl CentralGattSession {
    pub fn begin_enable_notifications(
        &self,
        characteristic_id: u64,
        mode: NotificationModeRequest,
    ) -> Result<Arc<CentralNotifications>, BlengFfiError> {
        let binding = self.binding().clone();
        let handoff = binding.submit(|bleng, conn, session| {
            bleng.begin_enable_notifications_lane(
                conn,
                session,
                GattCharacteristicId {
                    value: characteristic_id,
                },
                mode,
            )
        })?;
        Ok(Arc::new(CentralNotifications {
            binding,
            enable: handoff.operation,
            delivery: handoff.delivery,
            confirmed_subscription: OnceLock::new(),
        }))
    }
}

#[uniffi::export]
impl CentralNotifications {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Option<NotificationMode>, BlengFfiError> {
        let receipt = wait_value(&self.enable, timeout_ms).await?;
        let _ = self.confirmed_subscription.set(receipt.subscription);
        Ok(receipt.actual_mode)
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.enable).await
    }

    pub async fn next_observation(
        &self,
        timeout_ms: u32,
    ) -> Result<ForeignNotificationObservation, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let delivery = Arc::clone(&self.delivery);
        match self
            .enable
            .observe_with_timeout(timeout_ms, async move { delivery.next_event().await })
            .await
        {
            Ok(Ok(NotificationEvent::Value { value })) => {
                Ok(ForeignNotificationObservation::Value { value })
            }
            Ok(Ok(NotificationEvent::Ended(end))) => Ok(ForeignNotificationObservation::Ended {
                reason: end_reason(end.reason),
            }),
            Ok(Err(error)) => Ok(ForeignNotificationObservation::Ended {
                reason: delivery_error_outcome(error)?,
            }),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
    }

    /// Batched pull: waits up to `timeout_ms` for the first item, then returns up to `max_values`
    /// (clamped to 1..=256) already-buffered values in one crossing. Same single-pull rule as
    /// `next_observation`: a second outstanding pull of either kind answers `delivery.pull_busy`.
    pub async fn next_observations(
        &self,
        max_values: u32,
        timeout_ms: u32,
    ) -> Result<ForeignNotificationBatch, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let max = max_values.clamp(1, MAX_NOTIFICATION_BATCH) as usize;
        let delivery = Arc::clone(&self.delivery);
        match self
            .enable
            .observe_with_timeout(timeout_ms, async move { delivery.next_events(max).await })
            .await
        {
            Ok(Ok(events)) => {
                let mut batch = ForeignNotificationBatch {
                    values: Vec::with_capacity(events.len()),
                    ended: None,
                };
                for event in events {
                    match event {
                        NotificationEvent::Value { value } => batch.values.push(value),
                        NotificationEvent::Ended(end) => {
                            batch.ended = Some(end_reason(end.reason));
                        }
                    }
                }
                Ok(batch)
            }
            Ok(Err(error)) => Ok(ForeignNotificationBatch {
                values: Vec::new(),
                ended: Some(delivery_error_outcome(error)?),
            }),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
    }

    pub fn begin_disable(&self) -> Result<Arc<CentralNotificationDisable>, BlengFfiError> {
        let subscription = self
            .confirmed_subscription
            .get()
            .copied()
            .or_else(|| self.delivery.observed_subscription_id())
            .ok_or_else(|| {
                BlengFfiError::from(OperationFailure::new(
                    FailureDomain::Submission,
                    "notification.subscription_unknown",
                    "no subscription has been observed for this capability",
                ))
            })?;
        let operation = self.binding.submit(|bleng, conn, session| {
            bleng.begin_disable_notifications(conn, session, subscription)
        })?;
        Ok(Arc::new(CentralNotificationDisable { operation }))
    }

    pub fn detach(&self) {
        self.delivery.detach();
    }

    pub fn delivery_snapshot(&self) -> ForeignNotificationDeliverySnapshot {
        let snapshot = self.delivery.snapshot();
        ForeignNotificationDeliverySnapshot {
            queued_values: snapshot.queued_values,
            queued_bytes: snapshot.queued_bytes,
            bound: snapshot.bound,
            pull_pending: snapshot.pull_pending,
        }
    }
}

#[uniffi::export]
impl CentralNotificationDisable {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_unit(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}
