//! The scan predicates a platform cannot express natively.
//!
//! Both platforms push the service-UUID and (Android) manufacturer-data filters down into the radio,
//! so this module deliberately does **not** re-check advertised services: an overflow advertisement
//! can omit a service it matched, and re-checking would drop a row the platform already accepted.
//! Everything the radio cannot express — name prefix, exact name, company id, manufacturer payload
//! (prefix or masked equality), minimum RSSI — is decided here, once.

use blehub::{ManufacturerData, ManufacturerDataFilter, ScanOptions};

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
