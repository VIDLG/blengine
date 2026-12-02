//! Backend provider selection.
//!
//! This names the backend the host can build **for real**: the Rust CoreBluetooth backend
//! (`apple-rust-backend`, `platforms/apple-rust`), assembled directly with no handoff. Every
//! other build reports `NotLinked` instead of silently substituting a test double.
//!
//! A backend the host should *not* build — an in-memory double, a device lab, a stack a foreign
//! platform host assembled — is injected instead of named: `Host::assemble_with(backend, label)`.
//! That is the same seam iOS/Android use, so "who created the radio" has exactly one answer.

use std::sync::Arc;

use blehub::{BleBackend, BleHubError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// The Rust CoreBluetooth backend (macOS/iOS), linked via `apple-rust-backend`.
    AppleRust,
}

impl BackendChoice {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            // `apple`/`macos` are the names older recipes and operator habits use; they now
            // name the only Apple backend there is.
            "apple" | "macos" | "apple-rust" | "apple_rust" | "rust" => Some(Self::AppleRust),
            _ => None,
        }
    }

    /// Stable label used as the recovery `backend_id` and in CLI output.
    pub fn label(self) -> &'static str {
        match self {
            Self::AppleRust => "apple-rust",
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    NotLinked,
    AppleRust(BleHubError),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLinked => write!(
                formatter,
                "the Apple backend is not linked into this build; rebuild with `--features apple-rust-backend` on an Apple target, or use `--backend fake` (development only, not RF)"
            ),
            Self::AppleRust(error) => {
                write!(formatter, "the Apple backend could not be created: {error}")
            }
        }
    }
}

impl std::error::Error for ProviderError {}

pub fn backend(choice: BackendChoice) -> Result<Arc<dyn BleBackend>, ProviderError> {
    match choice {
        BackendChoice::AppleRust => apple_rust_backend(),
    }
}

fn apple_rust_backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    #[cfg(all(target_vendor = "apple", feature = "apple-rust-backend"))]
    {
        crate::apple_rust::backend()
    }
    #[cfg(not(all(target_vendor = "apple", feature = "apple-rust-backend")))]
    {
        Err(ProviderError::NotLinked)
    }
}
