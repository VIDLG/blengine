//! The Apple platform backend, written in Rust against CoreBluetooth.
//!
//! `blehub` owns the canonical contract; this crate owns one implementation of
//! [`blehub::BleBackend`] for `target_vendor = "apple"` (macOS today, iOS next). It replaces the
//! Swift `BleHubApple` backend and, with it, the Swift/UniFFI handoff that used to sit between the
//! Rust host and the platform.
//!
//! The crate is deliberately not a general-purpose BLE library: it implements exactly the
//! canonical boundary, maps CoreBluetooth's delegate callbacks into canonical events, and keeps no
//! state the engine already owns.
//!
//! # Threading
//!
//! CoreBluetooth delivers delegate callbacks on the serial dispatch queue the manager was created
//! with; commands may arrive from any thread. All backend state is therefore behind one mutex and
//! every native call is made while that mutex is held, so the delegate queue and command callers
//! share a single serialization point. Native calls are asynchronous (CoreBluetooth never invokes a
//! delegate synchronously from these methods), so the mutex is never re-entered.
//!
//! Events are collected under the lock and pushed to the canonical ingress *after* it is released:
//! the event sink is caller-owned and may not synchronously call back into this backend.

#![cfg(target_vendor = "apple")]

mod backend;
mod lease;
mod mapper;
mod model;
mod native;
mod restore;
mod shared;

pub use backend::AppleBackend;
