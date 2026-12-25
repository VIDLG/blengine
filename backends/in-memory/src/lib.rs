//! An in-memory [`BleBackend`]: one simulated radio, no OS Bluetooth stack.
//!
//! It is a **development backend**, not RF evidence: it powers demos on a machine without a radio,
//! simulator/emulator lanes, and the engine tests. It is a first-class backend rather than a test
//! double, which is what lets `bleng::provider` name it (`BackendChoice::InMemory`) and makes the
//! same implementation the one every tier runs.
//!
//! Linking it is the caller's build decision: `bleng`'s `in-memory-backend` feature. Without that
//! feature the name still parses and assembly fails with the provider's typed `NotLinked` error,
//! exactly as an unlinked Apple backend does.
//!
//! [`BleBackend`]: bleng_core::BleBackend

pub mod environment;
mod model;

pub use environment::FakeBackend;
