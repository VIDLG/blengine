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
