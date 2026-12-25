//! The Apple platform backend, written in Rust against CoreBluetooth.
//!
//! `bleng-core` owns the canonical contract; this crate owns the single implementation of
//! [`bleng_core::BleBackend`] for `target_vendor = "apple"` (macOS and iOS).
//!
//! The crate is deliberately not a general-purpose BLE library: it implements exactly the
//! canonical boundary, maps CoreBluetooth's delegate callbacks into canonical events, and keeps no
//! state the engine already owns.
//!
//! # Threading
//!
//! CoreBluetooth delivers delegate callbacks on the private serial dispatch queue the manager was
//! created with; commands arrive on any caller thread, and watchdog expiries on the backend's own
//! timer thread. All backend state is behind one mutex, and the rule is:
//!
//! **Every Objective-C message to a CoreBluetooth object (manager, peripheral, service,
//! characteristic, descriptor) is sent while that mutex is held**, from whichever of those three
//! threads holds it: commands and delegate callbacks inside their own lock section, the watchdog
//! inside the lock section that retires the link (`shared::expire`), and `dispose` inside the
//! section that marks the state disposed. The mutex is therefore the single serialization point
//! for both native objects and backend state, and the decision to send a message and the message
//! itself are never separated by an unlock (so a watchdog cancel can never land on a link a later
//! `connect` reopened).
//!
//! Two things happen outside the lock, deliberately: retaining/releasing handles (atomic and
//! thread-safe in the Objective-C runtime; `dispose` releases its last handles after unlocking so
//! a final `dealloc` never runs under the lock), and reading the immutable Foundation values a
//! delegate method receives as arguments.
//!
//! Deadlock freedom rests on two facts. CoreBluetooth's methods are asynchronous: none of them
//! invokes a delegate method synchronously or waits on the delegate queue, so a lock holder never
//! waits for the queue (the RF lanes exercise every command path this way). And nothing in this
//! crate ever dispatches synchronously onto the delegate queue, so the queue thread only ever
//! waits for the mutex, which every holder releases without waiting on anything else.
//!
//! Events are collected under the lock and pushed to the canonical ingress *after* it is released:
//! the event sink is caller-owned and must never be called back into synchronously.
//!
//! A panic inside a delegate method is contained before it can unwind into Objective-C (see
//! `delegate`).

#![cfg(target_vendor = "apple")]

mod backend;
mod connection;
mod delegate;
mod discovery;
mod gatt;
mod mapper;
mod model;
mod native;
mod recovery;
mod restore;
mod shared;
mod watchdog;

#[cfg(test)]
mod state_tests;

pub use backend::AppleBackend;
