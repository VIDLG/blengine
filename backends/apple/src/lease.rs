//! One CoreBluetooth controller lease per process.
//!
//! CoreBluetooth allows a process one central manager at a time in practice: a second manager
//! competes for the same controller and its callbacks, so two assembled backends in one process
//! would misreport each other's links.

use std::sync::atomic::AtomicBool;

use bleng_backend_kit::lease::ProcessLease;
use bleng_core::BackendError;

static LEASE: AtomicBool = AtomicBool::new(false);

/// Takes the process-wide CoreBluetooth controller lease.
pub(crate) fn acquire() -> Result<ProcessLease, BackendError> {
    ProcessLease::acquire(
        &LEASE,
        "another Apple backend owns the process CoreBluetooth controller lease",
    )
}
