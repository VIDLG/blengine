"""Package-line boundaries: the shipped native image is BLeng (`crates/bleng-ffi`).

`crates/blehub-uniffi` has been retired and folded into `crates/bleng-ffi` (exporting strictly
`bleng_core` and `bleng_ffi`). The release path is three npm lines plus the BLeng AAR and the BLeng
Apple package; this guard ensures retired fixture names never re-enter the release path.
"""

from __future__ import annotations

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]

#: The inputs that decide what `just package::*` exports. `tools/packaging/apple_uniffi.py` builds
#: both layouts, including the fixture, so it is deliberately not in this list.
RELEASE_PATH = (
    ROOT / "tools" / "packaging" / "dist.py",
    ROOT / "tools" / "tests" / "packaging" / "test_dist_consumer.py",
    ROOT / "tools" / "packaging" / "android_aar.py",
    ROOT / "just" / "package" / "mod.just",
    ROOT / ".github" / "workflows" / "packages.yml",
)

#: Strings that only the BleHub fixture (or a deleted BleHub package line) would introduce.
FIXTURE_MARKERS = (
    "blehub-uniffi",
    "blehub_uniffi",
    "blehub-android",
    "blehub-apple",
    "bleng-protocol",
    "bleng_protocol",
    "BleHubUniFfi",
    "BleHubApple",
)

#: The shipped image must be named somewhere in the release path, so the test cannot pass by
#: scanning the wrong (or empty) set of files.
PRODUCT_MARKER = "bleng-ffi"


class PackageBoundaryTests(unittest.TestCase):
    def test_release_path_never_names_the_blehub_fixture(self) -> None:
        for path in RELEASE_PATH:
            text = path.read_text(encoding="utf-8")
            for marker in FIXTURE_MARKERS:
                self.assertNotIn(
                    marker,
                    text,
                    f"{path.relative_to(ROOT)} must not reference the {marker} fixture",
                )

    def test_release_path_names_the_shipped_image(self) -> None:
        combined = "\n".join(path.read_text(encoding="utf-8") for path in RELEASE_PATH)
        self.assertIn(
            PRODUCT_MARKER,
            combined,
            "the release path must build the shipped bleng-ffi image",
        )


if __name__ == "__main__":
    unittest.main()
