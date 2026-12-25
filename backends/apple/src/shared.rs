//! Shared backend state wrapper and scan matching helpers.

use std::sync::Arc;
use std::time::Duration;

use bleng_core::{AdvertisementObservation, BleEvent};
use objc2_core_bluetooth::CBPeripheral;

use crate::mapper;
use crate::model::State;

#[cfg(test)]
pub(crate) use crate::watchdog::{expire, expire_locked, fail_closed_after_panic};
pub(crate) use bleng_backend_kit::command_completed;

/// The backend's shared state: [`bleng_backend_kit::shared::Shared`] over this platform's `State`,
/// which is where the "mutate under the lock, deliver after it" rule lives.
pub(crate) type Shared = bleng_backend_kit::shared::Shared<State>;

impl bleng_backend_kit::shared::EventSink for State {
    fn ingress(&self) -> Option<Arc<bleng_core::BackendEventIngressHandle>> {
        self.ingress.clone()
    }

    fn observe_emitted(&mut self, events: &[BleEvent]) {
        self.completed.observe_events(events);
    }
}

/// One backend's state, ready to share.
pub(crate) fn shared(io_timeout: Duration) -> Shared {
    Shared::new(State::new(io_timeout))
}

pub(crate) fn identifier_of(peripheral: &CBPeripheral) -> String {
    let uuid = unsafe { peripheral.identifier() };
    mapper::ns_uuid_string(&uuid)
}

/// The Apple scan predicate.
///
/// CoreBluetooth already applied the native service filter, so a non-empty `service_uuids` is not
/// re-checked against the advertised payload: an overflow advertisement can omit the service even
/// though it matched. The predicates themselves live in `bleng-backend-kit`, so this backend and the
/// Android one cannot disagree about a name prefix or an absent RSSI.
pub(crate) fn matches_options(
    options: &bleng_core::ScanOptions,
    observation: &AdvertisementObservation,
) -> bool {
    bleng_backend_kit::scan::matches(
        options,
        bleng_backend_kit::scan::Facts {
            local_name: observation.local_name.as_deref(),
            rssi: observation.rssi,
            manufacturer_data: &observation.manufacturer_data,
        },
    )
}
