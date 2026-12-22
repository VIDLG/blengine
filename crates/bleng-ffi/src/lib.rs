//! Unified foreign FFI image for Bleng (`libbleng_ffi` / `BlengFfi` / `dev.bleng_ffi`).
//!
//! Strictly two UniFFI components live in this image:
//! - `bleng_core`: shared canonical DTOs and facts (`AdapterSnapshot`, `OperationFailure`,
//!   `PlatformErrorDetails`, `FailureDomain`, `CompanionPresence`, `DeviceRecord`,
//!   `ScanOptions`, `AndroidScanOptions`, `ManufacturerDataFilter`, `WriteType`,
//!   `NotificationMode`, `ConnectionEndReason`, `NotificationEndReason`, `CancelOutcome`, etc.).
//! - `bleng_ffi`: the [`Central`] owner facade and owner-scoped capability views (`views::*`).
//!
//! Process-level retention glue for foreign shells (`hold`/`retire` tokens over `Central::owner_id`
//! via JNI on Android and C ABI on Apple platforms) is isolated in [`retention`].

#![cfg_attr(
    not(any(target_os = "android", target_os = "ios", target_os = "macos")),
    deny(unsafe_code)
)]
// UniFFI error enums return `OperationFailure` by value across the FFI boundary.
#![allow(clippy::result_large_err)]

mod central;
mod failure;
mod retention;
mod views;

pub use bleng_core;
pub use bleng_core::*;

pub use central::{
    Central, CentralFfiError, ForeignOwnerClose, ForeignOwnerStart, ForeignResourceCount,
};
pub use failure::BlengFfiError;
pub use views::{
    CentralAdapterObservation, CentralBond, CentralCompanionPresenceObservation, CentralConnect,
    CentralConnection, CentralConnectionPriority, CentralDescriptorRead, CentralDescriptorWrite,
    CentralDeviceQuery, CentralDisconnect, CentralGattDiscovery, CentralGattSession, CentralMtu,
    CentralNotificationDisable, CentralNotifications, CentralPeripheral, CentralPhy,
    CentralPlatformAdoption, CentralRead, CentralRefreshGattCache, CentralRssi, CentralScan,
    CentralScanStop, CentralWrite, ForeignAdapterObservation, ForeignBondProgress,
    ForeignCompanionPresenceObservation, ForeignConnectionEnd, ForeignGattCharacteristic,
    ForeignGattDescriptor, ForeignGattService, ForeignNotificationBatch,
    ForeignNotificationDeliverySnapshot, ForeignNotificationEndReason,
    ForeignNotificationObservation, ForeignScanAdvertisement, ForeignScanBatch,
    ForeignScanDeliverySnapshot, ForeignScanEnd, ForeignScanEndReason, ForeignScanObservation,
    ForeignStreamEndReason,
};

bleng_core::uniffi_reexport_scaffolding!();
uniffi::setup_scaffolding!();

#[cfg(test)]
#[path = "tests/ffi_scan.rs"]
mod ffi_scan_tests;
