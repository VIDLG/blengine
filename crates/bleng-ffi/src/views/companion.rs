//! Companion-device presence-stream capability on [`Central`].

use std::sync::{Arc, Weak};

use bleng::Bleng;
use bleng::failure::{companion_presence_delivery_failure, companion_presence_submission_failure};
use bleng::lanes::CompanionPresenceDelivery;
use bleng_core::CompanionPresence;

use crate::central::Central;
use crate::failure::{BlengFfiError, validate_timeout};
use crate::views::adapter::{ForeignStreamEndReason, pull_observation};

/// One settled companion-presence observation: either a transition or the end of observation.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignCompanionPresenceObservation {
    Presence { presence: CompanionPresence },
    Ended { reason: ForeignStreamEndReason },
}

/// Rust-created, owner-bound companion-presence observation capability.
#[derive(uniffi::Object)]
pub struct CentralCompanionPresenceObservation {
    // Weak reference so an idle observer never pins `Bleng` alive or defeats `Bleng::drop()`.
    bleng: Weak<Bleng>,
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
        pull_observation(
            &self.bleng,
            timeout_ms,
            async move { delivery.next_event().await },
            |presence| ForeignCompanionPresenceObservation::Presence { presence },
            |reason| ForeignCompanionPresenceObservation::Ended { reason },
            companion_presence_delivery_failure,
        )
        .await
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
                .map(|delivery| (Arc::downgrade(bleng), delivery))
                .map_err(|error| Box::new(companion_presence_submission_failure(error)))
        })?;
        Ok(Arc::new(CentralCompanionPresenceObservation {
            bleng,
            delivery,
        }))
    }
}
