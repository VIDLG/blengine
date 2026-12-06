use super::{BLUETOOTH_CENTRAL, declared};

#[test]
fn a_declared_background_mode_makes_the_bundle_identifier_the_restore_identity() {
    let modes = vec![BLUETOOTH_CENTRAL.to_owned()];
    assert_eq!(
        declared(Some(&modes), Some("com.example.app")).as_deref(),
        Some("com.example.app")
    );
}

#[test]
fn a_bundle_without_the_mode_never_asks_for_restoration() {
    let other = vec!["bluetooth-peripheral".to_owned(), "audio".to_owned()];
    assert_eq!(declared(Some(&other), Some("com.example.app")), None);
    assert_eq!(declared(Some(&[]), Some("com.example.app")), None);
    assert_eq!(declared(None, Some("com.example.app")), None);
}

#[test]
fn a_bundle_without_an_identifier_has_no_stable_restore_identity() {
    let modes = vec![BLUETOOTH_CENTRAL.to_owned()];
    assert_eq!(declared(Some(&modes), None), None);
}

#[test]
fn the_mode_match_is_exact() {
    let modes = vec!["bluetooth-central ".to_owned()];
    assert_eq!(declared(Some(&modes), Some("com.example.app")), None);
}
