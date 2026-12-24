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
//! restored peripherals are retained, pinned and delegated but reported to no one — adopting one
//! stays an explicit host decision (`query_devices` answers its id, `connect` adopts the link).
//! Exactly what is and is not restored is documented on the delegate's `willRestoreState`.

/// The restore identifier this process may request, or `None` when it may not ask for one.
#[cfg(not(target_os = "ios"))]
pub(crate) fn identifier() -> Option<String> {
    None
}

#[cfg(any(target_os = "ios", test))]
mod ios {
    /// The background mode that permits CoreBluetooth state restoration.
    pub(super) const BLUETOOTH_CENTRAL: &str = "bluetooth-central";

    /// The decision itself, separated from how the bundle is read so it can be checked off-device.
    pub(super) fn declared(
        background_modes: Option<&[String]>,
        bundle_identifier: Option<&str>,
    ) -> Option<String> {
        let modes = background_modes?;
        if !modes.iter().any(|mode| mode == BLUETOOTH_CENTRAL) {
            return None;
        }
        bundle_identifier
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn identifier() -> Option<String> {
        use objc2_foundation::{NSArray, NSBundle, NSString};

        /// The Info.plist key listing the app's background modes.
        const BACKGROUND_MODES_KEY: &str = "UIBackgroundModes";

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
}

#[cfg(target_os = "ios")]
pub(crate) use ios::identifier;

#[cfg(test)]
use ios::{BLUETOOTH_CENTRAL, declared};

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;
