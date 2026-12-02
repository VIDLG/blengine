"""Rules the RN Android package must ship for a *minifying* app, each one measured.

An RN consumer's release build is minified only when it opts in
(`enableProguardInReleaseBuilds = true`; the template default is false), so these rules stayed
invisible until one was actually built. With the flag on and none of them, the formal host failed
in three different ways, in this order:

1. `R8: Missing class java.awt.Component` — JNA's desktop entry point. Build-time failure; the fix
   is in the `dev.blengine:bleng` AAR's rules (`tests/ffi/runtime/android-bleng/bindings`), which is
   where JNA is introduced.
2. `ClassNotFoundException … com.margelo.nitro.blengreactnative.HybridBlengCentral` — Nitro creates
   its hybrid objects from JNI **by class name**, and `react-native-nitro-modules` ships no consumer
   rules of its own.
3. `Can't obtain peer field ID for class com.sun.jna.Pointer` — JNA reads its own fields
   reflectively; also an AAR-level rule.

The Rust seam (`BleHubSeam`) is the fourth: it lives in the AAR and is pinned by
`tools/test_package_bleng_android.py`, while the Tauri plugin's copy of the same rule is pinned by
`tools/tests/test_plugin_minify.py`. This module covers what belongs to the RN package.
"""

from __future__ import annotations

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
RULES = ROOT / "integrations" / "react-native-bleng" / "android" / "consumer-rules.pro"


class RnConsumerRulesTests(unittest.TestCase):
    def test_nitro_hybrid_objects_survive_minification(self) -> None:
        # Nitro's runtime looks these classes up by name; R8 sees no Java callers and removes them.
        contents = RULES.read_text(encoding="utf-8")
        self.assertIn(
            "-keep class com.margelo.nitro.blengreactnative.** { *; }",
            contents,
            "Nitro creates `com.margelo.nitro.blengreactnative.*` from JNI by name; without this "
            "rule a minified release fails on the first session",
        )

    def test_the_session_adapter_namespace_is_kept(self) -> None:
        contents = RULES.read_text(encoding="utf-8")
        self.assertIn("-keep class dev.blengine.reactnative.bleng.** { *; }", contents)


if __name__ == "__main__":
    unittest.main()
