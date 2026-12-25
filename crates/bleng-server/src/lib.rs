//! One typed session: one protocol, one BLE owner, several local carriers.
//!
//! A front end supplies a [`serve::OwnerSource`] and chooses a Unix domain socket,
//! stdio, or loopback HTTP + WebSocket. The daemon shares one `Bleng` engine
//! across client sessions. Leases, scan fan-out,
//! notification delivery, pending-operation timeouts, reattach on `hello`, and
//! resource-zero teardown are the code every carrier runs; no front end re-implements
//! a BLE operation.
//!
//! The crate embeds no UI and ships no binary: a dashboard is passed to
//! [`serve::serve_config_with_dashboard`] by whoever built one.

#![deny(unsafe_code)]

pub mod frame;
mod http;
pub use bleng_wire as protocol;
pub mod serve;
