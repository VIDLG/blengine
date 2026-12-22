//! Frozen peripheral Profile loader (`multifunction-rf-v2-{a,b}.json`).
//!
//! Ensures every RF scene derives advertised service UUIDs, local names, characteristic/descriptor
//! UUIDs, initial readbacks, and notification values strictly from the reviewed Profile file
//! instead of hardcoding values inside test code.

use std::fs;
use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("failed to read profile file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse profile JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("profile has no advertised service UUID")]
    MissingServiceUuid,
    #[error("profile missing characteristic role '{0}'")]
    MissingRole(String),
    #[error("invalid hex string '{0}' in profile")]
    InvalidHex(String),
}

pub type ProfileResult<T> = std::result::Result<T, ProfileError>;

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileAdvertising {
    pub local_name: String,
    #[serde(default)]
    pub require_local_name: bool,
    #[serde(default)]
    pub service_uuids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileDescriptor {
    pub uuid: String,
    #[serde(default)]
    pub properties: Vec<String>,
    #[serde(default)]
    pub initial_value_hex: String,
}

impl ProfileDescriptor {
    pub fn initial_value(&self) -> ProfileResult<Vec<u8>> {
        decode_hex(&self.initial_value_hex)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileCharacteristic {
    pub role: String,
    pub uuid: String,
    #[serde(default)]
    pub properties: Vec<String>,
    #[serde(default)]
    pub initial_value_hex: String,
    #[serde(default)]
    pub descriptors: Vec<ProfileDescriptor>,
}

impl ProfileCharacteristic {
    pub fn initial_value(&self) -> ProfileResult<Vec<u8>> {
        decode_hex(&self.initial_value_hex)
    }

    /// Derive a deterministic payload guaranteed to differ from `initial_value`.
    pub fn distinct_write_payload(&self) -> ProfileResult<Vec<u8>> {
        let mut bytes = self.initial_value()?;
        if bytes.is_empty() {
            bytes.push(0x5A);
        } else {
            bytes[0] ^= 0x5A;
            if bytes[0] == 0 {
                bytes[0] = 0xA5;
            }
        }
        Ok(bytes)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileService {
    pub uuid: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub advertise: bool,
    #[serde(default)]
    pub characteristics: Vec<ProfileCharacteristic>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FixtureProfile {
    pub schema_version: u32,
    pub profile_id: String,
    #[serde(default)]
    pub notification_value_hex: String,
    pub advertising: ProfileAdvertising,
    #[serde(default)]
    pub services: Vec<ProfileService>,
}

impl FixtureProfile {
    pub fn load(path: impl AsRef<Path>) -> ProfileResult<Self> {
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn primary_service_uuid(&self) -> ProfileResult<&str> {
        self.advertising
            .service_uuids
            .first()
            .map(String::as_str)
            .or_else(|| self.services.first().map(|s| s.uuid.as_str()))
            .ok_or(ProfileError::MissingServiceUuid)
    }

    pub fn local_name(&self) -> &str {
        &self.advertising.local_name
    }

    pub fn notification_value(&self) -> ProfileResult<Vec<u8>> {
        decode_hex(&self.notification_value_hex)
    }

    pub fn characteristic(&self, role: &str) -> ProfileResult<&ProfileCharacteristic> {
        self.services
            .iter()
            .flat_map(|s| s.characteristics.iter())
            .find(|c| c.role == role)
            .ok_or_else(|| ProfileError::MissingRole(role.to_owned()))
    }
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn decode_hex(raw: &str) -> ProfileResult<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if !trimmed.len().is_multiple_of(2) {
        return Err(ProfileError::InvalidHex(raw.to_owned()));
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| ProfileError::InvalidHex(raw.to_owned()))?;
        let val =
            u8::from_str_radix(s, 16).map_err(|_| ProfileError::InvalidHex(raw.to_owned()))?;
        out.push(val);
    }
    Ok(out)
}
