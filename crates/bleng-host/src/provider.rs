//! Backend provider selection.
//!
//! This names the backends the host can build **for real**: today the Swift `AppleBleBackend`
//! (macOS, `apple-backend`), reached through the canonical one-shot backend handoff (see
//! `build.rs` and `platforms/apple-host`). Every other build reports `NotLinked` instead of silently
//! substituting a test double.
//!
//! A backend the host should *not* build — an in-memory double, a device lab, a stack a foreign
//! platform host assembled — is injected instead of named: `Host::assemble_with(backend, label)`.
//! That is the same seam iOS/Android use, so "who created the radio" has exactly one answer.

use std::sync::Arc;

use blehub::{BleBackend, BleHubError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// The Swift `AppleBleBackend` (macOS), linked via the `apple-backend` feature.
    Apple,
}

impl BackendChoice {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "apple" | "macos" => Some(Self::Apple),
            _ => None,
        }
    }

    /// Stable label used as the recovery `backend_id` and in CLI output.
    pub fn label(self) -> &'static str {
        match self {
            Self::Apple => "apple",
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    NotLinked,
    AppleLaunch { status: i32 },
    AppleHandoff(BleHubError),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLinked => write!(
                formatter,
                "the Apple backend is not linked into this build; rebuild with `--features apple-backend` on macOS or iOS (requires the Apple UniFFI staging package), or use `--backend fake` (development only, not RF)"
            ),
            Self::AppleLaunch { status } => write!(
                formatter,
                "the Apple backend launcher failed with status {status}"
            ),
            Self::AppleHandoff(error) => {
                write!(formatter, "the Apple backend handoff failed: {error}")
            }
        }
    }
}

impl std::error::Error for ProviderError {}

pub fn backend(choice: BackendChoice) -> Result<Arc<dyn BleBackend>, ProviderError> {
    match choice {
        BackendChoice::Apple => apple_backend(),
    }
}

fn apple_backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"))]
    {
        crate::apple::backend()
    }
    #[cfg(not(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend")))]
    {
        Err(ProviderError::NotLinked)
    }
}
