"""The Android seam survives an app that minifies: one keep rule, pinned to its source.

`BlengSeam`'s static methods are not called from Java or Kotlin — they are found from Rust with
`GetStaticMethodID` by name and JNI signature. R8 cannot see that, so it treats them as unreachable.
Measured on a minified release build of `examples/tauri-quickstart` (AGP `optimization { enable =
true }`): 26 of the seam's 28 public statics were removed from `classes.dex`, leaving only
`initialize` — the one method Kotlin actually calls.

The plugin therefore ships a consumer rule (merged into every consuming app's R8 configuration),
and this module keeps that rule from drifting away from the class it protects:

* the rule must be class-wide (`{ *; }`), not a method whitelist — the seam's methods exist to be
  looked up by name, so a whitelist would silently stop protecting the next added capability;
* the class it names must be the seam's real name, derived here from its source path, so moving or
  renaming the file fails a test instead of breaking a release build on a phone;
* the Gradle module must actually pass the file to `consumerProguardFiles`, because a rule nobody
  ships protects nothing.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]

SEAM = (
    ROOT
    / "backends"
    / "android"
    / "java"
    / "dev"
    / "blengine"
    / "bleng"
    / "rust"
    / "BlengSeam.java"
)
# The platform-bound presence service is invoked by the system, not by app code, so R8 also sees
# no caller for its `onDeviceAppeared` / `onDeviceDisappeared` / `onDevicePresenceEvent` overrides.
SERVICE = SEAM.with_name("CompanionDeviceService.java")
ANDROID = ROOT / "integrations" / "tauri-plugin-bleng" / "android"
RULES = ANDROID / "consumer-rules.pro"
GRADLE = ANDROID / "build.gradle.kts"

PACKAGE = re.compile(r"^package ([\w.]+);$", re.MULTILINE)
PUBLIC_STATIC = re.compile(r"public static [\w<>\[\], .]+?\s+(\w+)\(")
CONSUMER_RULES = re.compile(r"consumerProguardFiles\s*\(\s*\"([^\"]+)\"\s*\)")


def class_name(source: Path) -> str:
    """`dev.blengine.bleng.rust.BlengSeam`, derived from the source rather than restated."""
    text = source.read_text(encoding="utf-8")
    package = PACKAGE.search(text)
    if package is None:
        raise AssertionError(f"{source.relative_to(ROOT)} declares no package")
    return f"{package.group(1)}.{source.stem}"


def keep_rule(contents: str, name: str) -> str | None:
    """The `{ … }` body of a `-keep class <name>` rule, if the file has one."""
    rule = re.compile(
        rf"^-keep class {re.escape(name)}\s*\{{(.*?)\}}", re.MULTILINE | re.DOTALL
    )
    match = rule.search(contents)
    return None if match is None else match.group(1)


def assert_kept(case: unittest.TestCase, contents: str, name: str) -> None:
    """The class-wide rule exists; a method whitelist would stop protecting the next member."""
    body = keep_rule(contents, name)
    case.assertIsNotNone(
        body,
        f"{RULES.relative_to(ROOT)} must keep `{name}`; without it R8 removes runtime-only "
        "entry points",
    )
    assert body is not None
    case.assertIn(
        "*",
        body.replace(" ", ""),
        "keep the class class-wide (`{ *; }`): a method whitelist stops protecting the next "
        "capability that is added",
    )


class SeamMinificationTests(unittest.TestCase):
    def test_the_seam_has_runtime_only_entry_points(self) -> None:
        # The premise of the whole file: if these ever become ordinary Java calls, the rule is
        # unnecessary — and this test says so instead of leaving a stale comment behind.
        self.assertGreaterEqual(
            len(PUBLIC_STATIC.findall(SEAM.read_text(encoding="utf-8"))), 20
        )

    def test_the_rule_keeps_the_whole_seam(self) -> None:
        assert_kept(self, RULES.read_text(encoding="utf-8"), class_name(SEAM))

    def test_the_rule_keeps_the_presence_service(self) -> None:
        assert_kept(self, RULES.read_text(encoding="utf-8"), class_name(SERVICE))

    def test_the_module_ships_the_rule(self) -> None:
        declared = CONSUMER_RULES.findall(GRADLE.read_text(encoding="utf-8"))
        self.assertEqual(
            declared,
            [RULES.name],
            f"{GRADLE.relative_to(ROOT)} must pass {RULES.name} to `consumerProguardFiles`",
        )


if __name__ == "__main__":
    unittest.main()
