"""RN owns the ubrn keep rules. The AAR owns JNI and only instrumentation uses JNA."""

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

    def test_no_image_or_instrumentation_rules_in_the_rn_package_or_host(self) -> None:
        host = (
            ROOT / "tests/consumers/react-native-bleng/android/app/proguard-rules.pro"
        )
        for path in (RULES, host):
            with self.subTest(path=path):
                contents = path.read_text(encoding="utf-8")
                for token in (
                    "dev.bleng.**",
                    "dev.blengine.bleng.rust",
                    "dev.bleng_core",
                    "dev.bleng_ffi",
                    "com.sun.jna",
                    "java.awt",
                ):
                    self.assertNotIn(token, contents)


if __name__ == "__main__":
    unittest.main()
