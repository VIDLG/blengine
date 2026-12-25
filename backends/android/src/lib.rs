//! The Android platform backend, written in Rust over a thin Java seam.
//!
//! Android exposes BLE only through Java framework classes (`BluetoothManager`, `BluetoothAdapter`,
//! `BluetoothLeScanner`, `BluetoothGatt`, …), so an Android backend cannot be Java-free. This crate
//! keeps every decision in Rust — identity allocation, scan state, filtering, event shaping, and
//! the per-link I/O lane — and confines Java to
//! `java/dev/blengine/bleng/rust/BlengSeam.java`, which only forwards callbacks and performs the
//! framework call it is asked for.
//!
//! `bleng-core` owns the canonical contract; this crate owns the single implementation of
//! [`bleng_core::BleBackend`] for Android.
//!
//! # Threading
//!
//! Commands may arrive from any thread and Java callbacks arrive on Binder/framework threads. Both
//! take the same state mutex to mutate Rust state and collect canonical events, then release the
//! mutex before executing any [`io::NativeAction`] (JNI calls) or delivering events to the
//! caller-owned ingress.

mod backend;
mod bond;
mod companion;
mod io;
mod jni_bridge;
mod lifetime;
mod link;
mod mapper;
mod model;
mod scan;
mod topology;

#[cfg(test)]
mod state_tests;

pub use backend::AndroidBackend;
/// Captures the app's `Context` for the JNI seam. Called once by the app's own bootstrap (Java
/// `BlengSeam.initialize`), before any backend is constructed.
pub use jni_bridge::install_context;
