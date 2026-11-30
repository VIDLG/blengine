//! Reusable test doubles for the BleHub contract, in two explicit halves.
//!
//! - [`environment`] is a **simulated radio**: one peer you can drive end to end (adapter
//!   power, bonds, GATT, notifications, and a few peers that misbehave on purpose). Samples,
//!   the plugin's `dev-fake-backend` feature and the in-process mobile scenes assemble a real
//!   `Host` on top of it.
//! - the rest of the crate is a **scripted contract prober**: [`ScenarioBackend`] follows an
//!   [`EventScenario`], records commands and can reject cancellation, while
//!   [`BackendConformanceTracker`] asserts the contract a backend must honour. Engine tests use
//!   it to prove dispatch/event semantics rather than radio behaviour.
//!
//! Neither half is evidence about a real controller, peer or stack.

pub mod catalog;
mod conformance;
pub mod environment;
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
pub use scenario::{EventScenario, RecordedCommand, ScenarioDispatch};
pub use scenario_backend::{CancellationPolicy, ScenarioBackend, ScenarioBackendHandle};
