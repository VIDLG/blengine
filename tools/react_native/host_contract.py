"""Shared identity for the private React Native test host.

`SCHEME` / `APP_NAME` name the sample's Xcode target, which is unchanged. The **identities** are
the same `dev.blengine.*` identities every other test host uses: the Android package, the
simulator build's bundle id (`BUNDLE_ID`), and the derived test bundles. A **device** build does
not use `BUNDLE_ID`: its identifier is derived from the wildcard provisioning profile
(`<team>.bleng-rn-host`), which this repository cannot rename on its own.
"""

from __future__ import annotations

SCHEME = "BleHubBlengHost"
BUNDLE_ID = "dev.blengine.reactnative.host"
ANDROID_PACKAGE = "dev.blengine.reactnative.host"
ANDROID_ACTIVITY = f"{ANDROID_PACKAGE}.MainActivity"
APP_NAME = f"{SCHEME}.app"
