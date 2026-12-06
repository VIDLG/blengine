//! Optional compile-time backend provider selection (`BackendChoice` → `Arc<dyn BleBackend>`).
//!
//! All backend crates are off by default (`default = []`), keeping `bleng` strictly platform-free
//! unless an executable or surface adapter explicitly enables `apple-backend`, `android-backend`,
//! or `in-memory-backend`.

use std::sync::Arc;

use bleng_core::{BackendError, BleBackend};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// CoreBluetooth backend (`backends/apple`), linked via `apple-backend`.
    Apple,
    /// Android Framework BLE backend (`backends/android`), linked via `android-backend`.
    Android,
    /// Simulated radio backend (`backends/in-memory`), linked via `in-memory-backend`.
    InMemory,
}

impl BackendChoice {
    /// Parses a backend name from CLI flags, environment variables, or launch markers.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "apple" | "macos" => Ok(Self::Apple),
            "android" => Ok(Self::Android),
            "fake" | "in-memory" | "in_memory" => Ok(Self::InMemory),
            _ => Err(format!(
                "unknown backend `{value}`: expected `{}`, `{}` or `{}`",
                Self::Apple.label(),
                Self::Android.label(),
                Self::InMemory.label()
            )),
        }
    }

    /// Canonical label used in CLI output and receipt `backend=` lines.
    pub fn label(self) -> &'static str {
        match self {
            Self::Apple => "apple",
            Self::Android => "android",
            Self::InMemory => "fake",
        }
    }

    /// Cargo feature enabling this backend in the current build.
    pub fn feature(self) -> &'static str {
        match self {
            Self::Apple => "apple-backend",
            Self::Android => "android-backend",
            Self::InMemory => "in-memory-backend",
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    /// This build does not link the requested backend.
    NotLinked(BackendChoice),
    /// The Apple backend is linked but could not be constructed.
    Apple(BackendError),
    /// The Android backend is linked but could not be constructed.
    Android(BackendError),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLinked(choice) => {
                write!(
                    formatter,
                    "the `{}` backend is not linked into this build; rebuild with \
                     `--features {}` on a supported target{}",
                    choice.label(),
                    choice.feature(),
                    if *choice == BackendChoice::InMemory {
                        " (development only, not RF evidence)"
                    } else {
                        ""
                    }
                )
            }
            Self::Apple(error) => {
                write!(formatter, "the Apple backend could not be created: {error}")
            }
            Self::Android(error) => {
                write!(
                    formatter,
                    "the Android backend could not be created: {error}"
                )
            }
        }
    }
}

impl std::error::Error for ProviderError {}

pub fn backend(choice: BackendChoice) -> Result<Arc<dyn BleBackend>, ProviderError> {
    match choice {
        BackendChoice::Apple => apple_backend(),
        BackendChoice::Android => android_backend(),
        BackendChoice::InMemory => in_memory_backend(),
    }
}

fn apple_backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    #[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"))]
    {
        let backend = bleng_backend_apple::AppleBackend::new().map_err(ProviderError::Apple)?;
        Ok(Arc::new(backend))
    }
    #[cfg(not(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend")))]
    {
        Err(ProviderError::NotLinked(BackendChoice::Apple))
    }
}

fn android_backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    #[cfg(all(target_os = "android", feature = "android-backend"))]
    {
        let backend =
            bleng_backend_android::AndroidBackend::new().map_err(ProviderError::Android)?;
        Ok(Arc::new(backend))
    }
    #[cfg(not(all(target_os = "android", feature = "android-backend")))]
    {
        Err(ProviderError::NotLinked(BackendChoice::Android))
    }
}

fn in_memory_backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    #[cfg(feature = "in-memory-backend")]
    {
        Ok(Arc::new(bleng_backend_in_memory::FakeBackend::new()))
    }
    #[cfg(not(feature = "in-memory-backend"))]
    {
        Err(ProviderError::NotLinked(BackendChoice::InMemory))
    }
}

#[cfg(test)]
#[path = "tests/provider_tests.rs"]
mod tests;
