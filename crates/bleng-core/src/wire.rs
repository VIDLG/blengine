//! Wire/IPC projection helpers shared by Tauri (`@blengine/tauri-bleng`), front ends, and the
//! local daemon wire (`bleng-wire`), without pulling in daemon conversation frames.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
#[cfg(feature = "ts")]
use ts_rs::TS;

use crate::{
    AndroidScanOptions, BluetoothUuid, CommandDispatchError, ManufacturerDataFilter, ScanOptions,
};

/// Whether a scan is running, and under which session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ScanState {
    Idle,
    Active { session: String },
}

/// Advertisement predicates a caller asks the platform to apply to a scan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct ScanFilters {
    /// Require at least one of these service UUIDs (16/32/128-bit text).
    #[serde(default)]
    pub service_uuids: Vec<String>,
    /// Require the advertised local name to start with this prefix.
    #[serde(default)]
    pub name_prefix: Option<String>,
    /// Require this exact local name.
    #[serde(default)]
    pub exact_name: Option<String>,
    /// Require an advertisement RSSI at or above this value.
    #[serde(default)]
    pub min_rssi: Option<i16>,
    /// Require manufacturer data from this company.
    #[serde(default)]
    pub company_id: Option<u16>,
    /// Require this manufacturer-data predicate (a prefix, or masked equality).
    #[serde(default)]
    pub manufacturer_data: Option<ManufacturerDataPredicate>,
    /// Optional Android-only native scanner tuning (`None` keeps engine defaults).
    #[serde(default)]
    pub android: Option<AndroidScanOptions>,
    /// Report one device more than once instead of collapsing duplicates.
    #[serde(default)]
    pub allow_duplicates: bool,
}

/// A manufacturer-data predicate in wire form: `data` and `mask` are base64.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct ManufacturerDataPredicate {
    pub company_id: u16,
    pub data: String,
    #[serde(default)]
    pub mask: Option<String>,
}

/// Why a caller's advertisement filter cannot become a platform predicate.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScanFilterError {
    /// A service UUID the platform could not canonicalize.
    #[error("`{0}` is not a valid Bluetooth UUID")]
    InvalidUuid(String),
    /// A manufacturer-data field that is not canonical base64.
    #[error("manufacturer_data.{field} is not canonical base64")]
    BadBase64 { field: &'static str },
    /// A scan filter predicate that violates the canonical [`ScanOptions`] contract.
    #[error("{0}")]
    InvalidFilter(String),
}

impl ScanFilters {
    /// Converts wire predicates into the canonical [`ScanOptions`] contract.
    pub fn scan_options(&self) -> Result<ScanOptions, ScanFilterError> {
        if self.service_uuids.len() > crate::MAX_SERVICE_UUIDS {
            return Err(ScanFilterError::InvalidFilter(format!(
                "service_uuids exceeds {} entries",
                crate::MAX_SERVICE_UUIDS
            )));
        }
        let mut options = ScanOptions {
            name_prefix: self.name_prefix.clone(),
            exact_name: self.exact_name.clone(),
            min_rssi: self.min_rssi,
            company_id: self.company_id,
            android: self.android,
            allow_duplicates: self.allow_duplicates,
            ..ScanOptions::default()
        };
        for service in &self.service_uuids {
            let uuid = canonical_uuid(service)
                .map_err(|_| ScanFilterError::InvalidUuid(service.clone()))?;
            options.service_uuids.push(uuid);
        }
        if let Some(filter) = &self.manufacturer_data {
            let data =
                base64_decode(&filter.data).ok_or(ScanFilterError::BadBase64 { field: "data" })?;
            let mask = match &filter.mask {
                Some(mask) => {
                    Some(base64_decode(mask).ok_or(ScanFilterError::BadBase64 { field: "mask" })?)
                }
                None => None,
            };
            options.manufacturer_data = Some(ManufacturerDataFilter {
                company_id: filter.company_id,
                data,
                mask,
            });
        }
        options.validated().map_err(|error| match error {
            CommandDispatchError::InvalidRequest { detail } => {
                ScanFilterError::InvalidFilter(detail)
            }
            other => ScanFilterError::InvalidFilter(other.to_string()),
        })
    }
}

fn canonical_uuid(value: &str) -> Result<BluetoothUuid, String> {
    BluetoothUuid::canonicalize(value)
        .ok_or_else(|| format!("`{value}` is not a valid Bluetooth UUID"))
}

/// Canonicalize every UUID a caller sent, enforcing the contract bound or naming the first invalid entry.
pub fn canonical_uuids(values: &[String]) -> Result<Vec<BluetoothUuid>, String> {
    if values.len() > crate::MAX_SERVICE_UUIDS {
        return Err(format!(
            "service_uuids exceeds {} entries",
            crate::MAX_SERVICE_UUIDS
        ));
    }
    values.iter().map(|value| canonical_uuid(value)).collect()
}

/// Parse one canonical decimal wire id, naming the field that was wrong.
pub fn parse_id(field: &str, value: &str) -> Result<u64, String> {
    crate::contract::parse_canonical_u64(value)
        .ok_or_else(|| format!("`{field}` `{value}` is not a decimal id"))
}

/// Serializes bytes as canonical base64 (padding required).
pub fn base64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Decodes canonical base64; `None` for anything that is not valid canonical base64.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    STANDARD.decode(text).ok()
}

#[cfg(test)]
#[path = "tests/wire_tests.rs"]
mod tests;
