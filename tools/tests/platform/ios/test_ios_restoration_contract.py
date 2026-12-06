"""The Apple apps must declare the background mode CoreBluetooth restoration depends on.

The backend's *decision* is Rust and already unit-tested
(`backends/apple/src/restore.rs`): the restore identifier is the bundle id, and only when
`UIBackgroundModes` lists `bluetooth-central` — asking for the identifier without the mode makes
CoreBluetooth abort the process instead of returning an error. What no Rust test can see is whether
the **app bundle** actually declares it: a plist edit that drops the mode turns restoration off
silently, with every test still green.

This is the native-path precondition, not the relaunch proof. A developer-initiated termination
(`devicectl device process terminate`) does not make iOS relaunch the app, so a deterministic
"restored state adopted" test needs a system-initiated relaunch, which the lane cannot provoke. The
mode being declared, and the owner starting, is what can be checked on every run.
"""

from __future__ import annotations

import plistlib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]

#: Every shipped iOS app that assembles the Rust Apple owner.
APPS = (
    ROOT / "tests/consumers/react-native-bleng/ios/BleHubBlengHost/Info.plist",
    ROOT / "tests/consumers/tauri-bleng/Info.plist",
    ROOT / "examples/tauri-quickstart/Info.plist",
)


def info_plist(path: Path) -> dict[str, object]:
    with path.open("rb") as stream:
        loaded = plistlib.load(stream)
    if not isinstance(loaded, dict):
        raise TypeError(f"{path} is not an Info.plist dictionary")
    return loaded


class AppleRestorationContractTests(unittest.TestCase):
    def test_every_ios_app_declares_bluetooth_central(self) -> None:
        for path in APPS:
            with self.subTest(app=path.parent.name):
                self.assertTrue(path.is_file(), path)
                modes = info_plist(path).get("UIBackgroundModes")
                self.assertIsInstance(
                    modes, list, f"{path} declares no background modes"
                )
                self.assertIn("bluetooth-central", modes)

    def test_the_usage_strings_stay_beside_the_mode(self) -> None:
        # CoreBluetooth's usage description is the other half of the same plist contract: without
        # it the first scan is a TCC violation, and a bundle that lost it would still pass the
        # background-mode check above.
        for path in APPS:
            with self.subTest(app=path.parent.name):
                self.assertIn(
                    "NSBluetoothAlwaysUsageDescription",
                    info_plist(path),
                    f"{path} lost its Bluetooth usage string",
                )


if __name__ == "__main__":
    unittest.main()
