//! One typed session: one protocol, one BLE owner, several local carriers.
//!
//! A front end — the sample CLI, an editor host, or an in-process test — uses it as the
//! single-client state machine: it assembles a `serve::Daemon` and then supplies one
//! transport — a Unix domain socket, stdio, loopback HTTP + WebSocket, or an in-memory pipe
//! ([`inproc`]). Leases, scan fan-out, notification delivery, pending-operation timeouts,
//! reattach on `hello` and resource-zero teardown are the code every carrier runs; no
//! front end re-implements a BLE operation.
//!
//! The crate embeds no UI and ships no binary: a dashboard is passed to
//! [`serve::serve_config_with_dashboard`] by whoever built one.
//!
//! # Platform boundary
//!
//! The portable half — `serve`'s session loop, [`serve::serve_stdio`], [`inproc`]
//! and [`protocol`] — carries no Unix assumption, so an in-process session builds on every target.
//!
//! Two carriers are Unix-only today: the socket carrier (`serve`'s listener loop and `probe_owner`)
//! and [`client`], both of which speak over a `UnixStream`. `http` is Unix-gated only because it
//! writes its token file with `0600` permissions. **Windows has not been built yet** — the portability
//! of this subset is structural (no Unix API on the portable path), not verified, because no
//! Windows target is installed in this environment.

#[cfg(unix)]
pub mod client;
pub mod frame;
#[cfg(unix)]
mod http;
pub mod inproc;
pub use bleng_protocol as protocol;
pub mod serve;
