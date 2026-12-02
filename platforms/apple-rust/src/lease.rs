//! One backend per process.
//!
//! CoreBluetooth allows a process one central manager at a time in practice: a second manager
//! competes for the same controller and its callbacks, so two assembled backends in one process
//! would misreport each other's links. The Swift backend held this as a process-wide lease; the
//! Rust backend keeps the same rule until the engine can model two owners.

use std::sync::atomic::{AtomicBool, Ordering};

static LEASE: AtomicBool = AtomicBool::new(false);

/// The process-wide CoreBluetooth controller lease.
pub(crate) struct AppleBackendLease {
    owned: bool,
}

impl AppleBackendLease {
    /// Takes the lease, or reports that another backend already owns the controller.
    pub(crate) fn acquire() -> Option<Self> {
        if LEASE.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Self { owned: true })
    }

    /// Releases the lease. Idempotent, so `dispose` and `Drop` can both call it.
    pub(crate) fn release(&mut self) {
        if self.owned {
            self.owned = false;
            LEASE.store(false, Ordering::Release);
        }
    }
}

impl Drop for AppleBackendLease {
    fn drop(&mut self) {
        self.release();
    }
}
