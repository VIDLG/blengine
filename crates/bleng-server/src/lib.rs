//! One typed session: one protocol, one BLE owner, several local carriers.
//!
//! A front end — the sample CLI or an editor host — uses it as the single-client
//! state machine: it assembles a `serve::Daemon` and then supplies one transport —
//! a Unix domain socket, stdio, or loopback HTTP + WebSocket. Leases, scan fan-out,
//! notification delivery, pending-operation timeouts, reattach on `hello`, and
//! resource-zero teardown are the code every carrier runs; no front end re-implements
//! a BLE operation.
//!
//! The crate embeds no UI and ships no binary: a dashboard is passed to
//! [`serve::serve_config_with_dashboard`] by whoever built one.

pub mod frame;
#[cfg(unix)]
mod http;
pub use bleng_wire as protocol;
pub mod serve;
