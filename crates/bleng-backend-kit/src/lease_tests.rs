use std::sync::atomic::AtomicBool;

use bleng_core::BackendError;

use crate::lease::ProcessLease;

static TEST_SLOT: AtomicBool = AtomicBool::new(false);

#[test]
fn process_lease_is_exclusive_and_releases_on_explicit_release_or_drop() {
    let mut first = ProcessLease::acquire(&TEST_SLOT, "busy").expect("first acquire");
    assert!(first.is_held());
    assert!(matches!(
        ProcessLease::acquire(&TEST_SLOT, "busy"),
        Err(BackendError::ResourceBusy { .. })
    ));

    first.release();
    first.release(); // idempotent
    assert!(!first.is_held());

    {
        let second = ProcessLease::acquire(&TEST_SLOT, "busy").expect("second acquire");
        assert!(second.is_held());
        assert!(ProcessLease::acquire(&TEST_SLOT, "busy").is_err());
    }

    let third = ProcessLease::acquire(&TEST_SLOT, "busy").expect("after drop");
    drop(third);
}
