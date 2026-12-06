"""Parsing for the minified-APK verifier; no SDK, no device, no build."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from tools.platform.android.minified_seam import (
    class_block,
    declared_methods,
    java_class_name,
    methods_in,
    obfuscated_classes,
)

SEAM = "dev.blengine.bleng.rust.BlengSeam"


def dump(*classes: tuple[str, list[str]]) -> str:
    """A dexdump excerpt: one `Class descriptor` block per (Java name, methods) pair."""
    parts: list[str] = []
    for name, methods in classes:
        path = name.replace(".", "/")
        parts.append(f"  Class descriptor  : 'L{path};'")
        parts.append("    Access flags      : 0x0001 (PUBLIC)")
        for method in methods:
            parts.append(f"      #0              : (in L{path};)")
            parts.append(f"        name          : '{method}'")
            parts.append("        type          : '(J)V'")
        for field in ("<clinit>",):
            parts.append(f"      #1              : (in L{path};)")
            parts.append(f"        name          : '{field}'")
            parts.append("        type          : '()V'")
    return "\n".join(parts) + "\n"


class SeamDexTests(unittest.TestCase):
    def test_methods_are_found_in_the_seam_block_only(self) -> None:
        text = dump((SEAM, ["initialize", "startScan"]), ("com/other/Thing", ["bogus"]))
        self.assertEqual(
            methods_in(text, SEAM), {"initialize", "startScan", "<clinit>"}
        )
        self.assertIsNone(methods_in(text, "dev.blengine.bleng.rust.Absent"))
        self.assertNotIn("bogus", methods_in(text, SEAM) or set())

    def test_a_class_with_only_a_constructor_still_exists(self) -> None:
        # The failure this guards: R8 leaving the class but stripping its methods.
        text = dump((SEAM, []))
        self.assertEqual(methods_in(text, SEAM), {"<clinit>"})
        self.assertIsNotNone(class_block(text, SEAM))

    def test_obfuscated_names_are_recognised(self) -> None:
        text = dump(
            (SEAM, ["initialize"]), ("a/a", []), ("a/b/c", []), ("dev/blengine/App", [])
        )
        self.assertEqual(obfuscated_classes(text), 2)

    def test_source_declarations_exclude_private_members(self) -> None:
        source = (
            "package dev.blengine.bleng.rust;\n"
            "class BlengSeam {\n"
            "    public static void startScan(Context context) {}\n"
            "    public static byte[] topology(long connection) { return null; }\n"
            "    private static String helper() { return null; }\n"
            "}\n"
        )
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory, "BlengSeam.java")
            path.write_text(source, encoding="utf-8")
            self.assertEqual(declared_methods(path), {"startScan", "topology"})
            self.assertEqual(java_class_name(path), SEAM)


if __name__ == "__main__":
    unittest.main()
