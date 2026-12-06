"""Rules the RN Android package must ship for a *minifying* app, each one measured.

An RN consumer's release build is minified only when it opts in
(`enableProguardInReleaseBuilds = true`; the template default is false), so these rules stayed
invisible until one was actually built. With the flag on and none of them, the formal host failed
in three different ways, in this order:

1. `R8: Missing class java.awt.Component` — JNA's desktop entry point. Build-time failure; the fix
   is in the `dev.blengine:bleng` AAR's rules (`crates/bleng-ffi/android/bindings`), which is
   where JNA is introduced.
2. `ClassNotFoundException … com.margelo.nitro.blengreactnative.HybridBlengCentral` — Nitro creates
   its hybrid objects from JNI **by class name**, and `react-native-nitro-modules` ships no consumer
   rules of its own.
3. `Can't obtain peer field ID for class com.sun.jna.Pointer` — JNA reads its own fields
   reflectively; also an AAR-level rule.

The Rust seam (`BlengSeam`) is the fourth: it lives in the AAR and is pinned by
`tools/tests/packaging/test_package_bleng_android.py`, while the Tauri plugin's copy of the same rule is pinned by
`tools/tests/tauri/test_plugin_minify.py`. This module covers what belongs to the RN package.
"""

from __future__ import annotations

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
RULES = ROOT / "integrations" / "react-native-bleng" / "android" / "consumer-rules.pro"


class RnConsumerRulesTests(unittest.TestCase):
    def test_the_ubrn_bridge_module_survives_minification(self) -> None:
        # RN invokes `@ReactMethod` members and the module class by name; R8 sees no Java caller
        # for the codegen module's surface.
        contents = RULES.read_text(encoding="utf-8")
        self.assertIn(
            "-keep class dev.blengine.reactnative.bridge.** { *; }",
            contents,
            "the ubrn bridge module is addressed by name from RN; without this rule a minified "
            "release fails on the first JS call",
        )

    def test_the_image_keeps_travel_with_its_aar(self) -> None:
        # `dev.bleng_core.**` / `dev.bleng_ffi.**` are declared by the `dev.blengine:bleng` AAR's
        # own consumer rules; duplicating them here would suggest this package owns them.
        contents = RULES.read_text(encoding="utf-8")
        self.assertNotIn("-keep class dev.bleng.**", contents)
        self.assertNotIn("-keep class dev.bleng_core.**", contents)


if __name__ == "__main__":
    unittest.main()
