"""JNI boundaries: the Tauri plugin has none, and the platform seam's is pinned.

The Android plugin used to carry one Kotlin→Rust call (`noteFilesDir`), purely so the adapter's
development evidence could find the app sandbox. That put app plumbing on a hand-maintained JNI
symbol; it is gone — the plugin asks Tauri for `app.path().app_data_dir()`, so its Kotlin half
declares no `external fun` and its Rust exposes no `Java_*` symbol.

What remains is the real boundary, one tier down. `backends/android` is the Java half of the
Android backend, and every `native` method `BlengSeam.java` declares must have a matching Rust
export in `jni_bridge.rs`. Nothing type-checks that pair: a rename on either side compiles, and the
mismatch surfaces as `UnsatisfiedLinkError` when the class is first used on a phone. This module
pins it from both directions.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]

PLUGIN = ROOT / "integrations" / "tauri-plugin-bleng"
ANDROID = ROOT / "backends" / "android"
SEAM = ANDROID / "java" / "dev" / "blengine" / "bleng" / "rust" / "BlengSeam.java"
BRIDGE = ANDROID / "src" / "jni_bridge.rs"

KOTLIN_EXTERNAL = re.compile(r"^external fun (\w+)\(", re.MULTILINE)
JAVA_NATIVE = re.compile(r"\bnative\s+[\w\[\].<>]+\s+(\w+)\(", re.MULTILINE)
PACKAGE = re.compile(r"^package ([\w.]+);$", re.MULTILINE)
EXPORTED = re.compile(r"fn (Java_\w+)\(", re.MULTILINE)


def plugin_kotlin_externals() -> list[tuple[Path, str]]:
    """Every top-level `external fun` the plugin's Kotlin half declares, with its file."""
    declared: list[tuple[Path, str]] = []
    for path in sorted((PLUGIN / "android").rglob("*.kt")):
        for name in KOTLIN_EXTERNAL.findall(path.read_text(encoding="utf-8")):
            declared.append((path, name))
    return declared


def plugin_rust_exports() -> set[str]:
    exports: set[str] = set()
    for path in sorted((PLUGIN / "src").glob("*.rs")):
        exports |= set(EXPORTED.findall(path.read_text(encoding="utf-8")))
    return exports


def escape(identifier: str) -> str:
    """Kotlin's JNI mangling: `_` first (to `_1`), then package dots (to `_`)."""
    return identifier.replace("_", "_1").replace(".", "_")


def seam_symbol(method: str) -> str:
    """The JNI name a static native method of `BlengSeam` is exported under."""
    package = PACKAGE.search(SEAM.read_text(encoding="utf-8"))
    if package is None:
        raise AssertionError(f"{SEAM.relative_to(ROOT)} declares no package")
    return f"Java_{escape(package.group(1))}_{escape(SEAM.stem)}_{escape(method)}"


def seam_natives() -> set[str]:
    return set(JAVA_NATIVE.findall(SEAM.read_text(encoding="utf-8")))


def bridge_exports() -> set[str]:
    return set(EXPORTED.findall(BRIDGE.read_text(encoding="utf-8")))


class PluginHasNoJniSurfaceTests(unittest.TestCase):
    def test_the_kotlin_half_declares_no_external_function(self) -> None:
        declared = plugin_kotlin_externals()
        self.assertEqual(
            declared,
            [],
            "the plugin resolves app directories through Tauri; a Kotlin→Rust call would be a "
            "second, hand-maintained JNI contract",
        )

    def test_the_plugin_exports_no_java_symbol(self) -> None:
        self.assertEqual(plugin_rust_exports(), set())


class SeamBoundaryTests(unittest.TestCase):
    def test_disconnect_status_and_best_effort_close_signatures(self) -> None:
        seam = SEAM.read_text(encoding="utf-8")
        bridge = BRIDGE.read_text(encoding="utf-8")
        for method, result, descriptor in (
            ("disconnectGatt", "int", "I"),
            ("closeGatt", "void", "V"),
        ):
            with self.subTest(method=method):
                self.assertRegex(seam, rf"public static {result} {method}\(long \w+\)")
                self.assertRegex(bridge, rf"\"{method}\",\s*\"\(J\){descriptor}\"")

    def test_every_seam_native_is_exported(self) -> None:
        exported = bridge_exports()
        for method in sorted(seam_natives()):
            with self.subTest(method=method):
                self.assertIn(
                    seam_symbol(method),
                    exported,
                    f"{SEAM.relative_to(ROOT)} declares `native {method}`, but "
                    f"{BRIDGE.relative_to(ROOT)} exports no matching symbol",
                )

    def test_the_bridge_exports_nothing_the_seam_did_not_declare(self) -> None:
        # An export nobody declares is a leftover contract: either the Java side was renamed (the
        # first test catches that) or the callback was removed and the export stayed.
        declared = {seam_symbol(method) for method in seam_natives()}
        self.assertEqual(bridge_exports() - declared, set())


if __name__ == "__main__":
    unittest.main()
