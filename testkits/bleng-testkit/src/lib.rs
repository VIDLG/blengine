//! Reusable test doubles for the BackendGate contract, in two explicit halves.
//!
//! - [`environment`] is a **simulated radio**: one peer you can drive end to end (adapter
//!   power, bonds, GATT, notifications, and a few peers that misbehave on purpose). It lives in
//!   `backends/in-memory` — a first-class backend `bleng` can name — and is re-exported
//!   here so a test that wants the simulated radio writes one import, one path.
//! - the rest of the crate is a **scripted contract prober**: [`ScenarioBackend`] follows an
//!   [`EventScenario`], records commands and can reject cancellation, while
//!   [`BackendConformanceTracker`] asserts the contract a backend must honour. Engine tests use
//!   it to prove dispatch/event semantics rather than radio behaviour.
//!
//! Neither half is evidence about a real controller, peer or stack.

#![deny(unsafe_code)]

pub mod catalog;
mod conformance;
pub use bleng_backend_in_memory::environment;
mod fixtures;
mod projection;
mod recording_sink;
mod runner;
mod scenario;
mod scenario_backend;

pub use conformance::{
    BackendConformanceTracker, BackendContractViolation, CommandEventKind, CompletionExpectation,
};
pub use fixtures::{
    advertisement_observation_fixture, duplicate_gatt_database_fixture,
    unified_event_catalog_fixture,
};
pub use projection::{EventDisposition, ProjectedCommandOutcome, ReferenceProjection};
pub use recording_sink::{RecordingSink, SinkBehavior};
pub use scenario::{CommandKind, EventScenario, RecordedCommand, ScenarioDispatch};
pub use scenario_backend::{CancellationPolicy, ScenarioBackend, ScenarioBackendHandle};
