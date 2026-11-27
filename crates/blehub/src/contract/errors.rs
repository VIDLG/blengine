use super::Platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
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
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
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
    fn identity(&self) -> Option<String> {
        let named = match (self.name.as_deref(), self.code.as_deref()) {
            (Some(name), Some(code)) => Some(format!("{name}/{code}")),
            (Some(name), None) => Some(name.to_owned()),
            (None, Some(code)) => Some(format!("code {code}")),
            (None, None) => None,
        };
        let status = match (named.as_ref(), self.status) {
            (None, Some(status)) => Some(format!("status {status}")),
            _ => None,
        };
        let att = self.att_code.map(|code| format!("att {code}"));
        let parts: Vec<String> = [named, status, att].into_iter().flatten().collect();
        if parts.is_empty() {
            return None;
        }
        Some(format!("{:?} {}", self.platform, parts.join(", ")))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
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

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum BleHubError {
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
    #[error("FFI contract error: {detail}")]
    FfiContract { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for BleHubError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::FfiContract {
            detail: error.reason,
        }
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    fn error(details: Option<PlatformErrorDetails>) -> BleEventError {
        BleEventError {
            category: BleErrorCategory::Protocol,
            message: "CoreBluetooth characteristic write with response failed".to_owned(),
            platform_details: details.map(Box::new),
        }
    }

    #[test]
    fn platform_identity_keeps_the_att_code() {
        let formatted = error(Some(PlatformErrorDetails {
            platform: Platform::Apple,
            code: Some("13".to_owned()),
            name: Some("CBATTErrorDomain".to_owned()),
            message: Some("The value's length is invalid.".to_owned()),
            status: Some(13),
            att_code: Some(13),
        }))
        .to_string();

        assert_eq!(
            formatted,
            "Protocol: CoreBluetooth characteristic write with response failed \
             [Apple CBATTErrorDomain/13, att 13]"
        );
    }

    #[test]
    fn platform_identity_falls_back_to_the_numeric_status() {
        let formatted = error(Some(PlatformErrorDetails {
            platform: Platform::Android,
            code: None,
            name: None,
            message: None,
            status: Some(-2147483648),
            att_code: None,
        }))
        .to_string();

        assert!(formatted.ends_with(" [Android status -2147483648]"));
    }

    #[test]
    fn bare_or_absent_details_add_nothing() {
        let bare = error(Some(PlatformErrorDetails {
            platform: Platform::Apple,
            code: None,
            name: None,
            message: None,
            status: None,
            att_code: None,
        }));

        assert_eq!(
            bare.to_string(),
            "Protocol: CoreBluetooth characteristic write with response failed"
        );
        assert_eq!(error(None).to_string(), bare.to_string());
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum CommandDispatchError {
    #[error("BleHub is closed; cannot dispatch command")]
    Closed,
    #[error("invalid command request: {detail}")]
    InvalidRequest { detail: String },
    #[error("invalid backend state: {detail}")]
    InvalidState { detail: String },
    #[error("operation was not found: {target_command_id:?}")]
    OperationNotFound { target_command_id: super::CommandId },
    #[error("operation already completed: {target_command_id:?}")]
    OperationAlreadyCompleted { target_command_id: super::CommandId },
    #[error("operation cannot be cancelled: {target_command_id:?}")]
    OperationNotCancellable { target_command_id: super::CommandId },
    #[error("backend resource exhausted: {detail}")]
    ResourceExhausted { detail: String },
    #[error("backend unavailable for command dispatch: {detail}")]
    BackendUnavailable {
        detail: String,
        platform_details: Option<Box<PlatformErrorDetails>>,
    },
    #[error("backend does not support this operation: {detail}")]
    NotSupported { detail: String },
    #[error("unexpected foreign backend exception: {detail}")]
    FfiContract { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for CommandDispatchError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::FfiContract {
            detail: error.reason,
        }
    }
}
