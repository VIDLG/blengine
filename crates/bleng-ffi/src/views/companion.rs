//! Companion-device presence-stream capability on [`Central`].

use std::sync::Arc;

use bleng::Bleng;
use bleng::failure::{companion_presence_delivery_failure, companion_presence_submission_failure};
use bleng::lanes::{CompanionPresenceDelivery, StreamDeliveryError};
use bleng_core::{CompanionPresence, FailureDomain};

use crate::central::Central;
use crate::failure::{BlengFfiError, bleng_failure, validate_timeout};
use crate::views::adapter::ForeignStreamEndReason;

/// One settled companion-presence observation: either a transition or the end of observation.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignCompanionPresenceObservation {
    Presence { presence: CompanionPresence },
    Ended { reason: ForeignStreamEndReason },
}

/// Rust-created, owner-bound companion-presence observation capability.
#[derive(uniffi::Object)]
pub struct CentralCompanionPresenceObservation {
    bleng: Arc<Bleng>,
    delivery: Arc<CompanionPresenceDelivery>,
}

impl Drop for CentralCompanionPresenceObservation {
    fn drop(&mut self) {
        self.delivery.detach();
    }
}

#[uniffi::export]
impl CentralCompanionPresenceObservation {
    /// Ends observation only. The association, the engine, and every other observer are untouched.
    pub fn detach(&self) {
        self.delivery.detach();
    }

    /// Waits for one presence transition, bounded by the caller's deadline.
    pub async fn next_observation(
        &self,
        timeout_ms: u32,
    ) -> Result<ForeignCompanionPresenceObservation, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let delivery = Arc::clone(&self.delivery);
        match self
            .bleng
            .observe_with_timeout(timeout_ms, async move { delivery.next_event().await })
            .await
        {
            Ok(Ok(presence)) => Ok(ForeignCompanionPresenceObservation::Presence { presence }),
            Ok(Err(StreamDeliveryError::OwnerRetired)) => {
                Ok(ForeignCompanionPresenceObservation::Ended {
                    reason: ForeignStreamEndReason::OwnerClosed,
                })
            }
            Ok(Err(StreamDeliveryError::Detached)) => {
                Ok(ForeignCompanionPresenceObservation::Ended {
                    reason: ForeignStreamEndReason::Detached,
                })
            }
            Ok(Err(other)) => Err(BlengFfiError::from(companion_presence_delivery_failure(
                other,
            ))),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
    }
}

#[uniffi::export]
impl Central {
    /// Begins bounded observation of companion-device presence transitions.
    pub fn begin_observe_companion_presence(
        &self,
    ) -> Result<Arc<CentralCompanionPresenceObservation>, BlengFfiError> {
        let (bleng, delivery) = self.submit(|bleng| {
            bleng
                .observe_companion_presence()
                .map(|delivery| (Arc::clone(bleng), delivery))
                .map_err(|error| Box::new(companion_presence_submission_failure(error)))
        })?;
        Ok(Arc::new(CentralCompanionPresenceObservation {
            bleng,
            delivery,
        }))
    }
}
