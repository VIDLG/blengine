use super::BackendError;

/// Backend compatibility value: the canonical contract revision a backend was built against.
///
/// It changes only for an **incompatible** contract revision — a new required backend method,
/// a changed command/event/error shape, or a removed public item — never for an additive change a
/// previously built backend can still serve. Assembly compares it before binding, so a stale backend
/// fails with a typed contract error instead of surfacing as a missing callback at first use.
pub const BLENG_CONTRACT_VERSION: u32 = 9;

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn bleng_contract_version() -> u32 {
    BLENG_CONTRACT_VERSION
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum Platform {
    Windows,
    Android,
    Apple,
    Linux,
    Test,
}

/// Whether read completions and unsolicited updates carry independently identified value snapshots.
/// A distinct callback without an immutable value argument is insufficient.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueCallbackMode {
    #[default]
    Exclusive,
    IndependentSnapshots,
}

/// Characteristic-local conflicts, evaluated independently over actor and native evidence.
/// Descriptor operations and writes use the FIFO without consuming a value callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GattAccess {
    Read(ValueCallbackMode),
    Write,
    EnableNotifications,
    DisableNotifications,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GattActivity {
    Reading,
    Transitioning,
    Subscribed,
}

impl GattAccess {
    /// Route identity, duplicate subscriptions and queue capacity are checked separately.
    pub const fn conflicts_with(self, activity: GattActivity) -> bool {
        use GattActivity::{Reading, Subscribed, Transitioning};
        match self {
            Self::Read(mode) => match activity {
                Reading => false,
                Transitioning => true,
                Subscribed => matches!(mode, ValueCallbackMode::Exclusive),
            },
            Self::Write => false,
            Self::EnableNotifications | Self::DisableNotifications => {
                matches!(activity, Reading | Transitioning)
            }
        }
    }
}

/// Static backend metadata, queried once during assembly.
///
/// `platform` is the single platform identity of an assembled [`crate::BackendGate`], and
/// `contract_version` is verified before anything is bound. A command the backend cannot serve is
/// always refused at dispatch with [`crate::CommandDispatchError::NotSupported`] rather than
/// predicted from static capability flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub platform: Platform,
    pub contract_version: u32,
    pub value_callbacks: ValueCallbackMode,
}

impl BackendCapabilities {
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            contract_version: BLENG_CONTRACT_VERSION,
            value_callbacks: ValueCallbackMode::Exclusive,
        }
    }

    pub(crate) fn validated(self) -> Result<Self, BackendError> {
        if self.contract_version != BLENG_CONTRACT_VERSION {
            return Err(BackendError::ContractViolation {
                detail: format!(
                    "unsupported contract version {}; expected {}",
                    self.contract_version, BLENG_CONTRACT_VERSION
                ),
            });
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum AdapterState {
    /// No observation yet. This is the zero-information state, and the enum's `Default`.
    #[default]
    Unknown,
    /// Platform radio stack is resetting; cached native peripheral handles are invalidated.
    Resetting,
    Unavailable,
    PoweredOff,
    PoweredOn,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum AuthorizationState {
    NotRequired,
    /// Not asked yet. This is the zero-information state, and the enum's `Default`.
    #[default]
    NotDetermined,
    Denied,
    Restricted,
    Authorized,
}

/// One observation of the radio with its two runtime authorizations.
///
/// `Default` is the snapshot a client is told about before the owner's first observation:
/// an unknown radio with undetermined authorizations and no name. That is a real state, not
/// an error, so it has one definition rather than one per carrier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AdapterSnapshot {
    pub state: AdapterState,
    pub scan_authorization: AuthorizationState,
    pub connection_authorization: AuthorizationState,
    pub name: Option<String>,
}
