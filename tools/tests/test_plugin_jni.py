"""The plugin's Kotlin→Rust JNI boundary: one declared function, one exported symbol.

The Android half is Kotlin for exactly two reasons — it holds the `Activity`, and it can raise the
runtime permission dialog. Everything else is Rust. That leaves a single call *into* Rust, and a
JNI symbol name is a string two languages must agree on with no compiler in between:

* Kotlin declares `external fun <name>(…)` in a file of some package;
* Rust must export `Java_<package>_<File>Kt_<name>` (top-level functions live on the file's `Kt`
  facade class).

Nothing type-checks that pair: a rename on either side compiles, and the mismatch surfaces as
`UnsatisfiedLinkError` when the plugin is constructed on a device. This module pins it from both
directions, so a rename is a test failure instead of a crash on a phone.

It also pins the *shape* of the boundary: the Kotlin half may declare no other `external fun`, and
the plugin's Rust source may export no other `Java_*` symbol. One direction, one value — a second
one has to be argued for here.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

PLUGIN = ROOT / "integrations" / "tauri-plugin-bleng"
ANDROID_PACKAGE = "dev.blengine.bleng"
KOTLIN_DIR = (
    PLUGIN / "android" / "src" / "main" / "java" / Path(*ANDROID_PACKAGE.split("."))
)
RUST = PLUGIN / "src" / "android.rs"

EXTERNAL_FUN = re.compile(r"^external fun (\w+)\(", re.MULTILINE)
PACKAGE = re.compile(r"^package ([\w.]+)$", re.MULTILINE)
EXPORTED_SYMBOL = re.compile(r"fn (Java_\w+)\(", re.MULTILINE)


def kotlin_externals() -> list[tuple[Path, str]]:
    """`(source file, function name)` for every top-level `external fun` the Android half declares."""
    declared: list[tuple[Path, str]] = []
    for path in sorted(KOTLIN_DIR.glob("*.kt")):
        text = path.read_text(encoding="utf-8")
        for name in EXTERNAL_FUN.findall(text):
            declared.append((path, name))
    return declared


def escape(identifier: str) -> str:
    """Kotlin's JNI mangling: `_` first (to `_1`), then package dots (to `_`)."""
    return identifier.replace("_", "_1").replace(".", "_")


def expected_symbol(path: Path, name: str) -> str:
    """The JNI name Kotlin mangles a top-level function into."""
    text = path.read_text(encoding="utf-8")
    package = PACKAGE.search(text)
    if package is None:
        raise AssertionError(
            f"{path} declares no package, so its JNI name is not derivable"
        )
    return "Java_" + f"{escape(package.group(1))}_{escape(path.stem)}Kt_{escape(name)}"


def exported_symbols() -> set[str]:
    return set(EXPORTED_SYMBOL.findall(RUST.read_text(encoding="utf-8")))


class KotlinToRustBoundaryTests(unittest.TestCase):
    def test_every_kotlin_external_is_exported_by_rust(self) -> None:
        exported = exported_symbols()
        for path, name in kotlin_externals():
            with self.subTest(function=name):
                self.assertIn(
                    expected_symbol(path, name),
                    exported,
                    f"{path.relative_to(ROOT)} declares `external fun {name}`, but "
                    f"{RUST.relative_to(ROOT)} exports no matching symbol",
                )

    def test_rust_exports_nothing_kotlin_did_not_declare(self) -> None:
        # An exported Java_* symbol nobody calls is a leftover contract: either the Kotlin side
        # was renamed (the first test catches that) or the call was removed and the export stayed.
        declared = {expected_symbol(path, name) for path, name in kotlin_externals()}
        self.assertEqual(exported_symbols() - declared, set())

    def test_the_boundary_stays_one_call(self) -> None:
        # Not a style rule: each Kotlin→Rust call is a symbol with no compiler checking it, and the
        # Android half is meant to contain only what the platform alone can do.
        self.assertEqual(len(kotlin_externals()), 1)
        self.assertEqual(len(exported_symbols()), 1)


if __name__ == "__main__":
    unittest.main()
