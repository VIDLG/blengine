//! Single-backend-per-process RAII lease.
//!
//! Each native radio backend owns process-wide platform callbacks (CoreBluetooth central delegate
//! or Android JNI backend slot), so only one live backend instance may exist at a time.

use std::sync::atomic::{AtomicBool, Ordering};

use bleng_core::BackendError;

/// RAII guard over one process-wide `AtomicBool` backend slot.
pub struct ProcessLease {
    slot: &'static AtomicBool,
    released: bool,
}

impl ProcessLease {
    /// Claims `slot` or returns `BackendError::ResourceBusy`.
    pub fn acquire(slot: &'static AtomicBool, detail: &str) -> Result<Self, BackendError> {
        if slot.swap(true, Ordering::AcqRel) {
            return Err(BackendError::ResourceBusy {
                detail: detail.to_owned(),
            });
        }
        Ok(Self {
            slot,
            released: false,
        })
    }

    /// Releases the lease explicitly (idempotent).
    pub fn release(&mut self) {
        if !self.released {
            self.released = true;
            self.slot.store(false, Ordering::Release);
        }
    }

    pub fn is_held(&self) -> bool {
        !self.released
    }
}

impl Drop for ProcessLease {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
