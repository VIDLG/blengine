//! The Android platform backend, written in Rust over a thin Java seam.
//!
//! Android exposes BLE only through Java framework classes (`BluetoothManager`, `BluetoothAdapter`,
//! `BluetoothLeScanner`, `BluetoothGatt`, …), so an Android backend cannot be Java-free. This crate
//! keeps every decision in Rust — identity allocation, scan state, filtering, event shaping, and
//! later the per-link I/O lane — and confines Java to
//! `java/dev/blengine/blehub/rust/BleHubSeam.java`, which only forwards callbacks and performs the
//! framework call it is asked for.
//!
//! `blehub` owns the canonical contract; this crate owns one implementation of
//! [`blehub::BleBackend`] for `target_os = "android"` and replaces the Kotlin `platforms/android`
//! backend when it reaches parity.
//!
//! # Threading
//!
//! Commands may arrive from any thread and the Java callbacks arrive on whichever thread the
//! framework uses, so both take the same state mutex and both push canonical events only after it
//! is released. A callback never calls back into Java while holding the lock.
//!
//! # What this implementation covers today
//!
//! The adapter snapshot (state, authorizations, name) and one active scan with its platform
//! filters. Connection, GATT and the remaining inventories answer
//! [`CommandDispatchError::NotSupported`](blehub::CommandDispatchError::NotSupported) with a
//! detail that says so — a capability this backend cannot serve yet must fail closed, never look
//! like an empty success.

mod backend;
mod gatt;
mod jni_bridge;
mod mapper;
mod model;

pub use backend::AndroidBackend;
/// Captures the app's `Context` for the JNI seam. Called once by the app's own bootstrap (Java
/// `BleHubSeam.initialize`), before any backend is constructed.
pub use jni_bridge::install_context;
