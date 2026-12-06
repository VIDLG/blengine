use super::Platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BleErrorCategory {
    Permission,
    AdapterUnavailable,
    InvalidState,
    NotFound,
    Timeout,
    Cancelled,
    OperationAborted,
    Connection,
    Gatt,
    Protocol,
    NotSupported,
    Backend,
    Internal,
}

/// Platform diagnostics are boxed at every error-embedding site: the record is large (three
/// optional strings plus two numeric codes), and an unboxed copy in each error payload pushes
/// every `Result` return past clippy's error-size budget without adding value to the hot path.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PlatformErrorDetails {
    pub platform: Platform,
    pub code: Option<String>,
    pub name: Option<String>,
    pub message: Option<String>,
    /// Numeric platform status when the platform reports one.
    pub status: Option<i32>,
    /// Bluetooth ATT error code when the failure came from an ATT response.
    pub att_code: Option<i32>,
}

impl PlatformErrorDetails {
    /// Stable one-line identity for log lines: `platform domain/code`, the numeric status
    /// when there is no string code, and the ATT code when the failure came from an ATT
    /// response. Returns `None` when the platform reported nothing assertable, so the
    /// suffix never replaces the message with an empty marker.
    ///
    /// Public because every carrier renders this one rule: the contract's own `Display`
    /// (`BleEventError`) and the daemon's one-shot client both append it, and a second
    /// implementation in a downstream crate would drift from this one.
    pub fn identity(&self) -> Option<String> {
        use std::fmt::Write as _;

        if self.name.is_none()
            && self.code.is_none()
            && self.status.is_none()
            && self.att_code.is_none()
        {
            return None;
        }
        let mut out = String::new();
        let _ = write!(out, "{:?} ", self.platform);
        let mut has_part = false;
        match (self.name.as_deref(), self.code.as_deref(), self.status) {
            (Some(name), Some(code), _) => {
                let _ = write!(out, "{name}/{code}");
                has_part = true;
            }
            (Some(name), None, _) => {
                out.push_str(name);
                has_part = true;
            }
            (None, Some(code), _) => {
                let _ = write!(out, "code {code}");
                has_part = true;
            }
            (None, None, Some(status)) => {
                let _ = write!(out, "status {status}");
                has_part = true;
            }
            (None, None, None) => {}
        }
        if let Some(att) = self.att_code {
            if has_part {
                out.push_str(", ");
            }
            let _ = write!(out, "att {att}");
        }
        Some(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BleEventError {
    pub category: BleErrorCategory,
    pub message: String,
    pub platform_details: Option<Box<PlatformErrorDetails>>,
}

impl std::fmt::Display for BleEventError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}: {}", self.category, self.message)?;
        if let Some(identity) = self
            .platform_details
            .as_deref()
            .and_then(PlatformErrorDetails::identity)
        {
            write!(formatter, " [{identity}]")?;
        }
        Ok(())
    }
}

impl std::error::Error for BleEventError {}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BackendError {
    #[error("backend assembly failed: {detail}")]
    BackendAssembly { detail: String },
    #[error("backend cleanup failed: {detail}")]
    BackendCleanup {
        detail: String,
        platform_details: Option<Box<PlatformErrorDetails>>,
    },
    #[error("backend resource is busy: {detail}")]
    ResourceBusy { detail: String },
    #[error("invalid configuration `{field}`: {detail}")]
    InvalidConfiguration { field: String, detail: String },
    /// A backend broke the assembly contract (a push during bind, an unsupported contract
    /// version). Nothing was bound.
    #[error("backend contract violation: {detail}")]
    ContractViolation { detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommandDispatchError {
    #[error("backend gate is closed; cannot dispatch command")]
    Closed,
    #[error("invalid command request: {detail}")]
    InvalidRequest { detail: String },
    #[error("invalid backend state: {detail}")]
    InvalidState { detail: String },
    #[error("backend resource exhausted: {detail}")]
    ResourceExhausted { detail: String },
    #[error("backend unavailable for command dispatch: {detail}")]
    BackendUnavailable {
        detail: String,
        platform_details: Option<Box<PlatformErrorDetails>>,
    },
    #[error("backend does not support this operation: {detail}")]
    NotSupported { detail: String },
}

#[cfg(test)]
#[path = "../tests/errors_tests.rs"]
mod tests;
