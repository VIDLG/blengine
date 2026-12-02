//! CoreBluetooth state restoration, which only an iOS app lifecycle can request.
//!
//! iOS relaunches an app into the background to finish a Bluetooth task, and hands the central it
//! preserved to `centralManager:willRestoreState:` — but only when the manager was created with
//! `CBCentralManagerOptionRestoreIdentifierKey`. CoreBluetooth refuses that option outright
//! (`NSInternalInconsistencyException`) unless the app's Info.plist declares the
//! `bluetooth-central` background mode, so the platform's own rule is consulted first: a bundle
//! that does not declare the mode gets no option, and therefore no exception in place of a working
//! backend.
//!
//! macOS never asks. A Mac app is not relaunched to finish a Bluetooth task, and the Swift
//! implementation this crate replaces never requested restoration there either.
//!
//! The identifier itself is the app's bundle identifier: unique per app (so two apps cannot adopt
//! each other's preserved central) and stable across launches (so the OS can find it again). The
//! restored peripherals are kept native and reported to no one — adopting one stays an explicit
//! `query_devices` + `adopt_platform` decision by the host.

/// The Info.plist key listing the app's background modes.
#[cfg(target_os = "ios")]
const BACKGROUND_MODES_KEY: &str = "UIBackgroundModes";
/// The background mode that permits CoreBluetooth state restoration.
#[cfg(any(target_os = "ios", test))]
const BLUETOOTH_CENTRAL: &str = "bluetooth-central";

/// The restore identifier this process may request, or `None` when it may not ask for one.
pub(crate) fn identifier() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        declared_in_bundle()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// The decision itself, separated from how the bundle is read so it can be checked off-device.
#[cfg(any(target_os = "ios", test))]
fn declared(
    background_modes: Option<&[String]>,
    bundle_identifier: Option<&str>,
) -> Option<String> {
    let modes = background_modes?;
    if !modes.iter().any(|mode| mode == BLUETOOTH_CENTRAL) {
        return None;
    }
    bundle_identifier.map(str::to_owned)
}

#[cfg(target_os = "ios")]
fn declared_in_bundle() -> Option<String> {
    use objc2_foundation::{NSArray, NSBundle, NSString};

    // Every call below is a safe wrapper: the main bundle is immutable, and each value is
    // converted to an owned Rust string before the retained object drops.
    let bundle = NSBundle::mainBundle();
    let bundle_identifier = bundle.bundleIdentifier().map(|value| value.to_string());
    let mut background_modes: Option<Vec<String>> = None;
    if let Some(info) = bundle.infoDictionary() {
        let key = NSString::from_str(BACKGROUND_MODES_KEY);
        // `NSArray` downcasts only as its unparameterized form; each entry is then asked
        // whether it is the string this rule looks for.
        if let Some(value) = info.objectForKey(&key)
            && let Some(modes) = value.downcast_ref::<NSArray>()
        {
            let mut names = Vec::new();
            for mode in modes.iter() {
                if let Some(mode) = mode.downcast_ref::<NSString>() {
                    names.push(mode.to_string());
                }
            }
            background_modes = Some(names);
        }
    }
    declared(background_modes.as_deref(), bundle_identifier.as_deref())
}

#[cfg(test)]
mod tests {
    use super::declared;

    #[test]
    fn a_declared_background_mode_makes_the_bundle_identifier_the_restore_identity() {
        let modes = vec![super::BLUETOOTH_CENTRAL.to_owned()];
        assert_eq!(
            declared(Some(&modes), Some("com.example.app")).as_deref(),
            Some("com.example.app")
        );
    }

    #[test]
    fn a_bundle_without_the_mode_never_asks_for_restoration() {
        // CoreBluetooth raises when the option is passed without the mode, so "missing" must mean
        // "no option", never "the default identifier".
        let other = vec!["bluetooth-peripheral".to_owned(), "audio".to_owned()];
        assert_eq!(declared(Some(&other), Some("com.example.app")), None);
        assert_eq!(declared(Some(&[]), Some("com.example.app")), None);
        assert_eq!(declared(None, Some("com.example.app")), None);
    }

    #[test]
    fn a_bundle_without_an_identifier_has_no_stable_restore_identity() {
        let modes = vec![super::BLUETOOTH_CENTRAL.to_owned()];
        assert_eq!(declared(Some(&modes), None), None);
    }

    #[test]
    fn the_mode_match_is_exact() {
        let modes = vec!["bluetooth-central ".to_owned()];
        assert_eq!(declared(Some(&modes), Some("com.example.app")), None);
    }
}
