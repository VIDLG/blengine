//! Allocation is monotonic and refuses at the end rather than wrapping.

use super::*;

#[test]
fn ids_are_unique_and_start_at_zero() {
    let mut ids = Monotonic::new();
    assert_eq!(ids.allocate(), Some(0));
    assert_eq!(ids.allocate(), Some(1));
    assert_eq!(ids.allocate(), Some(2));
}

#[test]
fn an_exhausted_counter_refuses_instead_of_reusing() {
    let mut ids = Monotonic { next: u64::MAX };
    // `u64::MAX` is deliberately never handed out: every successful allocation is new.
    assert_eq!(ids.allocate(), None);
    assert_eq!(ids.allocate(), None);
}

#[test]
fn the_last_allocatable_id_is_handed_out_once() {
    let mut ids = Monotonic { next: u64::MAX - 1 };
    assert_eq!(ids.allocate(), Some(u64::MAX - 1));
    assert_eq!(ids.allocate(), None);
}
