//! The backend's shared state: identity index, one active scan, and event delivery.
//!
//! Commands and Java callbacks meet here. Both take the same mutex, mutate the same state and
//! collect canonical events, which are pushed to the ingress only after the mutex is released —
//! the sink is caller-owned and may not be re-entered from a Java callback thread.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use blehub::{
    AdapterSnapshot, AdvertisementObservation, BackendEventIngressHandle, BleErrorCategory,
    BleEvent, BleEventError, CommandId, ConnectionId, GattCharacteristicId, GattDescriptorId,
    GattServiceId, PeripheralId, ScanOptions, ScanSessionId,
};

use crate::gatt::{Link, retire_io};

/// The backend's shared state: [`blehub_backend::shared::Shared`] over this platform's `State`,
/// which is where the "mutate under the lock, deliver after it" rule lives.
pub(crate) type Shared = blehub_backend::shared::Shared<State>;

impl blehub_backend::shared::EventSink for State {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        self.ingress.clone()
    }
}

/// One scheduled watchdog: when, which link, which armed token.
pub(crate) use blehub_backend::timer::TimerHandle;

/// Expires one armed watchdog, if its token is still current.
///
/// Fail-closed: the active operation reports a timeout, queued work reports an abort, and the link
/// is dropped before the framework is asked to close it, so a late callback cannot complete
/// anything.
pub(crate) fn expire(shared: &Shared, connection_value: u64, token: u64) {
    let connection_id = ConnectionId {
        value: connection_value,
    };
    let removed = shared.act(|state, events| {
        let Some(link) = state.links.get_mut(&connection_value) else {
            return false;
        };
        if link.watchdog.map(|watchdog| watchdog.token) != Some(token) {
            return false;
        }
        let timeout = event_error(
            BleErrorCategory::Timeout,
            "the Android GATT operation watchdog expired",
        );
        let aborted = event_error(
            BleErrorCategory::OperationAborted,
            "the Android link retired a queued operation after its watchdog expired",
        );
        if let Some(command) = link.discovery.take() {
            events.push(BleEvent::CommandCompleted {
                command_id: command,
                error: Some(timeout.clone()),
            });
        }
        let Some(mut link) = state.links.remove(&connection_value) else {
            return false;
        };
        retire_io(&mut link, &timeout, &aborted, events);
        events.push(BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id,
            result: blehub::ConnectionStateResult::Err { error: timeout },
        });
        true
    });
    if removed {
        // Best-effort: the seam logs a refusal, and the link is already gone here.
        let _ = crate::jni_bridge::close_gatt(connection_value);
    }
}

/// The backend's whole mutable surface.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) disposed: bool,
    /// The links this backend owns, keyed by connection id.
    pub(crate) links: HashMap<u64, Link>,
    /// Never-reusing attribute id counters: the ids a discovery hands out must not come back.
    services: blehub_backend::ids::Monotonic,
    characteristics: blehub_backend::ids::Monotonic,
    descriptors: blehub_backend::ids::Monotonic,
    pub(crate) next_watchdog: u64,
    pub(crate) io_timeout: Duration,
    pub(crate) timers: Option<TimerHandle>,
    pub(crate) ingress: Option<Arc<BackendEventIngressHandle>>,
    /// The adapter's last answer, so a scan can refuse before touching the framework.
    pub(crate) adapter: Option<AdapterSnapshot>,
    pub(crate) scan: Option<ScanSession>,
    pub(crate) last_stopped_scan: Option<ScanSessionId>,
    /// Framework identity (a MAC address on Android) to the id this backend allocated, and back.
    identities: blehub_backend::identity::IdentityIndex,
    /// Bond requests the platform has accepted and has not yet answered, keyed by address.
    pub(crate) pending_bonds: HashMap<String, PendingBond>,
}

/// One accepted bond request waiting for the platform's own state broadcast.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingBond {
    pub(crate) command: CommandId,
    pub(crate) connection: u64,
    pub(crate) kind: BondRequestKind,
}

/// Which direction a pending bond request is going; the terminal state differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BondRequestKind {
    Create,
    Remove,
}

impl State {
    /// Arms the link's watchdog and schedules its expiry.
    pub(crate) fn arm_watchdog(&mut self, connection: u64) -> Option<u64> {
        let token = self.next_watchdog;
        self.next_watchdog = token.checked_add(1).unwrap_or(1);
        self.links.get_mut(&connection)?.watchdog = Some(crate::gatt::Watchdog { token });
        if let Some(handle) = &self.timers {
            let _ = handle.arm(Instant::now() + self.io_timeout, connection, token);
        }
        Some(token)
    }

    pub(crate) fn cancel_watchdog(&mut self, connection: u64) {
        if let Some(link) = self.links.get_mut(&connection) {
            link.watchdog = None;
        }
    }

    pub(crate) fn service_id(&mut self) -> Option<GattServiceId> {
        self.services
            .allocate()
            .map(|value| GattServiceId { value })
    }

    pub(crate) fn characteristic_id(&mut self) -> Option<GattCharacteristicId> {
        self.characteristics
            .allocate()
            .map(|value| GattCharacteristicId { value })
    }

    pub(crate) fn descriptor_id(&mut self) -> Option<GattDescriptorId> {
        self.descriptors
            .allocate()
            .map(|value| GattDescriptorId { value })
    }
}

/// The canonical terminal for a local failure.
pub(crate) fn event_error(category: BleErrorCategory, message: &str) -> BleEventError {
    BleEventError {
        category,
        message: message.to_owned(),
        platform_details: None,
    }
}

impl State {
    /// Allocates the one id a peer keeps for this backend's lifetime.
    ///
    /// Android's identity is the device address: stable for a bonded or advertising peer, and
    /// meaningless after a MAC rotation — which is exactly what "the same peer" means there.
    ///
    /// `None` means the id space is exhausted, which is unreachable in practice and still refuses
    /// rather than reusing an id: a stale command must never address a different peer.
    pub(crate) fn peripheral_id(&mut self, identity: &str) -> Option<PeripheralId> {
        self.identities
            .allocate(identity)
            .map(|value| PeripheralId { value })
    }

    /// The framework address behind an id this backend allocated.
    pub(crate) fn address_of(&self, id: PeripheralId) -> Option<&str> {
        self.identities.identity_of(id.value)
    }

    /// The id this backend already allocated for a framework identity, if any.
    ///
    /// Adoption asks this first: an address this backend handed out is known without asking the
    /// platform, and a platform answer cannot retract it.
    pub(crate) fn known_peripheral(&self, identity: &str) -> Option<PeripheralId> {
        self.identities
            .id_for(identity)
            .map(|value| PeripheralId { value })
    }
}

pub(crate) struct ScanSession {
    pub(crate) id: ScanSessionId,
    pub(crate) options: ScanOptions,
    /// The peers this scan already reported, so a duplicate is one row unless the caller asked for
    /// every advertisement.
    reported: std::collections::HashSet<String>,
}

impl ScanSession {
    pub(crate) fn new(id: ScanSessionId, options: ScanOptions) -> Self {
        Self {
            id,
            options,
            reported: std::collections::HashSet::new(),
        }
    }

    /// The predicates the platform cannot express, applied to the callback's own values.
    ///
    /// Service UUIDs are filtered by the scanner itself; every other predicate is shared with the
    /// Apple backend (`blehub_backend::scan`).
    pub(crate) fn accepts(
        &self,
        name: Option<&str>,
        rssi: Option<i16>,
        manufacturer_data: &[blehub::ManufacturerData],
    ) -> bool {
        blehub_backend::scan::matches(
            &self.options,
            blehub_backend::scan::Facts {
                local_name: name,
                rssi,
                manufacturer_data,
            },
        )
    }
}

/// One scan callback's facts, as the Java seam forwards them.
pub(crate) struct ScanObservation<'a> {
    pub(crate) identity: &'a str,
    pub(crate) local_name: Option<&'a str>,
    pub(crate) service_uuids: &'a [String],
    /// The advertisement's manufacturer sections, decoded from the seam's blob.
    pub(crate) manufacturer_data: &'a [blehub::ManufacturerData],
    /// The advertisement's service-data sections, decoded from the seam's blob.
    pub(crate) service_data: &'a [blehub::ServiceData],
    pub(crate) rssi: Option<i16>,
    pub(crate) connectable: Option<bool>,
}

/// Applies one forwarded result to the active scan and returns the canonical event it becomes.
pub(crate) fn scan_event(state: &mut State, observation: &ScanObservation<'_>) -> Option<BleEvent> {
    let scan_session_id = {
        let scan = state.scan.as_mut()?;
        if !scan.accepts(
            observation.local_name,
            observation.rssi,
            observation.manufacturer_data,
        ) {
            return None;
        }
        // One peer is one row unless the caller asked for every advertisement. The framework
        // reports each advertisement it hears, so this is where "duplicates: false" actually
        // happens — and it happens before the identity is registered, so a collapsed repeat never
        // allocates anything.
        if !scan.options.allow_duplicates && !scan.reported.insert(observation.identity.to_owned())
        {
            return None;
        }
        scan.id
    };
    let advertised_services = observation
        .service_uuids
        .iter()
        .filter_map(|value| blehub::BluetoothUuid::canonicalize(value))
        .collect();
    let peripheral_id = state.peripheral_id(observation.identity)?;
    Some(BleEvent::AdvertisementObserved {
        advertisement: AdvertisementObservation {
            scan_session_id,
            peripheral_id,
            local_name: observation.local_name.map(str::to_owned),
            advertised_services,
            manufacturer_data: observation.manufacturer_data.to_vec(),
            service_data: observation.service_data.to_vec(),
            rssi: observation.rssi,
            connectable: observation.connectable,
        },
    })
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
