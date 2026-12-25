#![deny(unsafe_code)]

mod backend;
mod contract;
mod gate;
mod ingress;
#[cfg(feature = "wire")]
mod wire;

pub use backend::BleBackend;
pub use contract::*;
pub use gate::BackendGate;
pub use ingress::{BackendEventIngressHandle, BleEventSink, EventIngressStatus, EventSinkError};
#[cfg(feature = "wire")]
pub use wire::{
    ManufacturerDataPredicate, ScanFilterError, ScanFilters, ScanState, base64_decode,
    base64_encode, canonical_uuids, parse_id,
};

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

#[cfg(all(test, feature = "ts"))]
#[path = "tests/export_tests.rs"]
mod export_tests;
