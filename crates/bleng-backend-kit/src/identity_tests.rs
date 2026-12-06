//! Idempotent allocation, the two-way answer, and the rule that an id never comes back.

use super::*;

#[test]
fn the_same_identity_always_answers_the_same_id() {
    let mut index = IdentityIndex::new();
    let first = index.allocate("AA:BB:CC:DD:EE:FF");
    assert_eq!(first, Some(0));
    assert_eq!(index.allocate("AA:BB:CC:DD:EE:FF"), first);
    assert_eq!(index.id_for("AA:BB:CC:DD:EE:FF"), first);
    assert_eq!(index.len(), 1);
}

#[test]
fn different_identities_get_different_ids() {
    let mut index = IdentityIndex::new();
    assert_eq!(index.allocate("first"), Some(0));
    assert_eq!(index.allocate("second"), Some(1));
    // The reverse direction is the identity that was actually handed out.
    assert_eq!(index.identity_of(0), Some("first"));
    assert_eq!(index.identity_of(1), Some("second"));
    assert_eq!(index.identity_of(2), None);
    assert_eq!(index.id_for("third"), None);
}

#[test]
fn clearing_forgets_identities_but_never_reuses_an_id() {
    let mut index = IdentityIndex::new();
    assert_eq!(index.allocate("peer"), Some(0));
    index.clear();
    assert!(index.is_empty());
    assert_eq!(index.id_for("peer"), None);
    // A peer first seen after the clear must not inherit the id of one that is gone.
    assert_eq!(index.allocate("peer"), Some(1));
}

#[test]
fn an_exhausted_index_refuses_instead_of_reusing() {
    let mut index = IdentityIndex {
        next: u64::MAX,
        ..IdentityIndex::default()
    };
    // u64::MAX itself is never handed out: the counter refuses to advance past the space.
    assert_eq!(index.allocate("last"), None);
    assert!(index.is_empty());
    assert_eq!(index.allocate("last"), None);
}

#[test]
fn bounded_index_evicts_oldest_unpinned_identity_without_reusing_ids() {
    let mut index = IdentityIndex::with_max_entries(2);
    let first = index.allocate("peer-a").unwrap();
    index.pin(first);
    let second = index.allocate("peer-b").unwrap();
    let third = index.allocate("peer-c").unwrap();

    // Pinned `first` stays, `second` is evicted, and re-allocating `peer-b` gets a brand-new id.
    assert_eq!(index.identity_of(first), Some("peer-a"));
    assert_eq!(index.identity_of(second), None);
    assert_eq!(index.identity_of(third), Some("peer-c"));

    let reallocated = index.allocate("peer-b").unwrap();
    assert!(reallocated > third);
}

#[test]
fn allocate_with_eviction_reports_evicted_entries_and_unpin_is_refcounted() {
    let mut index = IdentityIndex::with_max_entries(2);
    let (first, evicted) = index.allocate_with_eviction("peer-a").unwrap();
    assert!(evicted.is_empty());
    index.pin(first);
    index.pin(first);
    index.unpin(first); // still pinned once

    let (second, evicted) = index.allocate_with_eviction("peer-b").unwrap();
    assert!(evicted.is_empty());

    let (third, evicted) = index.allocate_with_eviction("peer-c").unwrap();
    assert_eq!(evicted, vec![(second, "peer-b".to_owned())]);
    assert_eq!(index.identity_of(first), Some("peer-a"));

    // Unpinning the last reference makes `first` eligible for eviction next.
    index.unpin(first);
    let (fourth, evicted) = index.allocate_with_eviction("peer-d").unwrap();
    assert_eq!(evicted, vec![(first, "peer-a".to_owned())]);
    assert!(fourth > third);
}
