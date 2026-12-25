//! The scan predicates a platform cannot express natively.
//!
//! Both platforms push the service-UUID and (Android) manufacturer-data filters down into the radio,
//! so this module deliberately does **not** re-check advertised services: an overflow advertisement
//! can omit a service it matched, and re-checking would drop a row the platform already accepted.
//! Everything the radio cannot express — name prefix, exact name, company id, manufacturer payload
//! (prefix or masked equality), minimum RSSI — is decided here, once.

use std::collections::{HashMap, VecDeque};

use bleng_core::{
    AdvertisementObservation, BluetoothUuid, ManufacturerData, ManufacturerDataFilter, ScanOptions,
    ScanSessionId, ServiceData,
};

/// Maximum distinct peer identities remembered for `allow_duplicates == false` deduplication in one
/// scan session, bounding memory during long RPA scans.
pub const DEFAULT_MAX_SEEN: usize = 4_096;

/// Bounded per-peer history of distinct observed local names and data payloads so repeated
/// multi-record or alternating `ADV_IND` / `SCAN_RSP` packets coalesce without unbounded growth.
const MAX_SEEN_NAMES_PER_PEER: usize = 8;
const MAX_SEEN_DATA_ENTRIES_PER_PEER: usize = 32;

/// Non-RSSI advertisement fields already delivered for one peer during a deduplicated scan.
///
/// BLE peripherals frequently split their advertising payload across `ADV_IND` (service UUIDs,
/// flags) and `SCAN_RSP` (`local_name`, `service_data`, `manufacturer_data`). When CoreBluetooth
/// or Android delivers `ADV_IND` first and the merged `SCAN_RSP` milliseconds later, suppressing
/// strictly by peer identity would drop `local_name` and `service_data`. Tracking the merged set
/// of observed fields lets `SCAN_RSP` enrichments through while still coalescing identical,
/// RSSI-only, and subset repeats (preventing oscillation if `ADV_IND` alternates with `SCAN_RSP`).
#[derive(Debug, Default)]
struct SeenAdvertisement {
    local_names: VecDeque<String>,
    advertised_services: VecDeque<BluetoothUuid>,
    manufacturer_data: VecDeque<ManufacturerData>,
    service_data: VecDeque<ServiceData>,
    connectable: Option<bool>,
}

impl SeenAdvertisement {
    fn from_observation(observation: &AdvertisementObservation) -> Self {
        let mut seen = Self::default();
        seen.merge_enrichment(observation);
        seen
    }

    fn merge_enrichment(&mut self, observation: &AdvertisementObservation) -> bool {
        let mut enriched = false;
        if let Some(name) = observation.local_name.as_deref()
            && !self.local_names.iter().any(|known| known.starts_with(name))
        {
            self.local_names
                .retain(|known| !name.starts_with(known.as_str()));
            if self.local_names.len() >= MAX_SEEN_NAMES_PER_PEER {
                self.local_names.pop_front();
            }
            self.local_names.push_back(name.to_owned());
            enriched = true;
        }
        for uuid in &observation.advertised_services {
            if !self.advertised_services.contains(uuid) {
                if self.advertised_services.len() >= MAX_SEEN_DATA_ENTRIES_PER_PEER {
                    self.advertised_services.pop_front();
                }
                self.advertised_services.push_back(uuid.clone());
                enriched = true;
            }
        }
        for entry in &observation.manufacturer_data {
            if !self.manufacturer_data.contains(entry) {
                if self.manufacturer_data.len() >= MAX_SEEN_DATA_ENTRIES_PER_PEER {
                    self.manufacturer_data.pop_front();
                }
                self.manufacturer_data.push_back(entry.clone());
                enriched = true;
            }
        }
        for entry in &observation.service_data {
            if !self.service_data.contains(entry) {
                if self.service_data.len() >= MAX_SEEN_DATA_ENTRIES_PER_PEER {
                    self.service_data.pop_front();
                }
                self.service_data.push_back(entry.clone());
                enriched = true;
            }
        }
        if let Some(connectable) = observation.connectable
            && self.connectable != Some(connectable)
        {
            self.connectable = Some(connectable);
            enriched = true;
        }
        enriched
    }
}

/// One active scan session plus optional bounded per-session peer deduplication.
#[derive(Debug)]
pub struct ActiveScan {
    pub session_id: ScanSessionId,
    pub options: ScanOptions,
    seen: HashMap<String, SeenAdvertisement>,
    seen_order: VecDeque<String>,
    max_seen: usize,
}

impl ActiveScan {
    /// Returns `true` if `observation` from `identity` should be delivered under `allow_duplicates`.
    ///
    /// When `allow_duplicates` is `false`, identical, RSSI-only, and subset repeats for a peer
    /// already seen in this session are coalesced, while `SCAN_RSP` enrichments or changed
    /// advertising fields (name, service UUIDs, manufacturer/service data, connectable) are
    /// delivered.
    pub fn should_deliver_advertisement(
        &mut self,
        identity: &str,
        observation: &AdvertisementObservation,
    ) -> bool {
        if self.options.allow_duplicates {
            return true;
        }
        if let Some(previous) = self.seen.get_mut(identity) {
            return previous.merge_enrichment(observation);
        }
        if self.seen.len() >= self.max_seen
            && let Some(evicted) = self.seen_order.pop_front()
        {
            self.seen.remove(&evicted);
        }
        let owned = identity.to_owned();
        self.seen.insert(
            owned.clone(),
            SeenAdvertisement::from_observation(observation),
        );
        self.seen_order.push_back(owned);
        true
    }
}

/// Outcome of validating a `stop_scan(session_id)` request against [`ScanTracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopScanCheck {
    /// `session_id` is currently active and should be stopped.
    Active,
    /// `session_id` was the most recently stopped session (idempotent success).
    AlreadyStopped,
    /// No matching scan session is active.
    NotActive,
}

/// Tracks the single active scan session and idempotent `stop_scan` state for a backend.
#[derive(Debug, Default)]
pub struct ScanTracker {
    active: Option<ActiveScan>,
    last_stopped: Option<ScanSessionId>,
}

impl ScanTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn active(&self) -> Option<&ActiveScan> {
        self.active.as_ref()
    }

    pub fn active_mut(&mut self) -> Option<&mut ActiveScan> {
        self.active.as_mut()
    }

    pub fn start(&mut self, session_id: ScanSessionId, options: ScanOptions) {
        self.active = Some(ActiveScan {
            session_id,
            options,
            seen: HashMap::new(),
            seen_order: VecDeque::new(),
            max_seen: DEFAULT_MAX_SEEN,
        });
        self.last_stopped = None;
    }

    pub fn stop_check(&self, session_id: ScanSessionId) -> StopScanCheck {
        match &self.active {
            Some(active) if active.session_id == session_id => StopScanCheck::Active,
            None if self.last_stopped == Some(session_id) => StopScanCheck::AlreadyStopped,
            _ => StopScanCheck::NotActive,
        }
    }

    /// Marks the active scan as stopped cleanly (making a duplicate `stop_scan` idempotent).
    pub fn finish_stop(&mut self, session_id: ScanSessionId) {
        self.active = None;
        self.last_stopped = Some(session_id);
    }

    /// Clears any active scan without marking it cleanly stopped (e.g., radio lost or disposed).
    pub fn take_active(&mut self) -> Option<ActiveScan> {
        self.active.take()
    }

    /// Ends any active scan with an error (marking its session stopped so a racing `stop_scan`
    /// remains idempotent) and emits `BleEvent::ScanStopped { result: Err { error } }`.
    /// Returns `true` if a scan was active.
    pub fn fail_active(
        &mut self,
        error: bleng_core::BleEventError,
        events: &mut Vec<bleng_core::BleEvent>,
    ) -> bool {
        let Some(active) = self.active.take() else {
            return false;
        };
        self.last_stopped = Some(active.session_id);
        events.push(bleng_core::BleEvent::ScanStopped {
            scan_id: active.session_id,
            result: bleng_core::ScanStopResult::Err { error },
        });
        true
    }

    /// Clears both active and idempotency state (e.g., on `dispose`).
    pub fn reset(&mut self) -> Option<ActiveScan> {
        self.last_stopped = None;
        self.active.take()
    }
}

/// Filters the Bluetooth HCI "RSSI not available" sentinel (`127` / `0x7F`).
pub fn normalize_rssi(raw: i16) -> Option<i16> {
    (raw != 127).then_some(raw)
}

/// The advertisement facts the predicates look at.
///
/// A backend that does not parse manufacturer sections passes an empty slice. That is the honest
/// answer: an absent payload never satisfies a manufacturer filter, and the contract's "not
/// reported" is not a match.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    pub local_name: Option<&'a str>,
    pub rssi: Option<i16>,
    pub manufacturer_data: &'a [ManufacturerData],
}

/// Evaluates BackendGate's full scan predicate (including `service_uuids`) against one mapped
/// [`AdvertisementObservation`]. Used by backends that do not pre-filter services in hardware.
pub fn matches_advertisement(
    options: &ScanOptions,
    observation: &AdvertisementObservation,
) -> bool {
    if !options.service_uuids.is_empty()
        && !options
            .service_uuids
            .iter()
            .any(|required| observation.advertised_services.contains(required))
    {
        return false;
    }
    matches(
        options,
        Facts {
            local_name: observation.local_name.as_deref(),
            rssi: observation.rssi,
            manufacturer_data: &observation.manufacturer_data,
        },
    )
}

/// Returns `true` when `options` carries any predicate evaluated in software by [`matches`].
///
/// Platforms that coalesce duplicate advertisements before delivering them to software filters
/// (such as CoreBluetooth when `AllowDuplicatesKey` is false) must request duplicate delivery from
/// the OS while software predicates are active and apply [`ActiveScan::should_deliver_advertisement`] after
/// [`matches`].
pub fn has_software_predicates(options: &ScanOptions) -> bool {
    options.name_prefix.is_some()
        || options.exact_name.is_some()
        || options.company_id.is_some()
        || options.manufacturer_data.is_some()
        || options.min_rssi.is_some()
}

/// Whether one advertisement satisfies every predicate in `options`.
pub fn matches(options: &ScanOptions, facts: Facts<'_>) -> bool {
    if let Some(prefix) = options.name_prefix.as_deref()
        && !facts
            .local_name
            .is_some_and(|name| name.starts_with(prefix))
    {
        return false;
    }
    if let Some(exact) = options.exact_name.as_deref()
        && facts.local_name != Some(exact)
    {
        return false;
    }
    if let Some(company_id) = options.company_id
        && !facts
            .manufacturer_data
            .iter()
            .any(|entry| entry.company_id == company_id)
    {
        return false;
    }
    if let Some(filter) = &options.manufacturer_data
        && !facts
            .manufacturer_data
            .iter()
            .any(|entry| filter_matches(filter, entry.company_id, &entry.payload))
    {
        return false;
    }
    if let Some(min_rssi) = options.min_rssi
        && facts.rssi.is_none_or(|rssi| rssi < min_rssi)
    {
        return false;
    }
    true
}

/// One manufacturer-data filter against one advertised entry.
fn filter_matches(filter: &ManufacturerDataFilter, company_id: u16, payload: &[u8]) -> bool {
    if company_id != filter.company_id || payload.len() < filter.data.len() {
        return false;
    }
    let Some(mask) = &filter.mask else {
        return payload.starts_with(&filter.data);
    };
    mask.len() == filter.data.len()
        && filter
            .data
            .iter()
            .zip(mask)
            .enumerate()
            .all(|(index, (expected, mask))| (payload[index] & mask) == (expected & mask))
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
