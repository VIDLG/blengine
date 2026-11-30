"""Unit tests for the Tauri window frontend-embedding gate."""

from __future__ import annotations

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from tools import desktop_window as window

EMBEDDED = b"""
assets/index-CS00uN-4.css
assets/index-DgjPDo20.js
tauri://localhost/index.html
"""

DEV_MODE = b"""
tauri://localhost/index.html
http://localhost:5173
"""


class InspectTests(unittest.TestCase):
    def test_embedded_assets_are_found(self) -> None:
        report = window.inspect(EMBEDDED)
        self.assertTrue(report.ok)
        self.assertEqual(report.script_assets, ("assets/index-DgjPDo20.js",))
        self.assertEqual(report.style_assets, ("assets/index-CS00uN-4.css",))

    def test_a_dev_mode_binary_has_no_script_asset(self) -> None:
        report = window.inspect(DEV_MODE)
        self.assertFalse(report.ok)
        self.assertEqual(report.script_assets, ())
        self.assertEqual(report.style_assets, ())

    def test_index_html_alone_is_not_evidence(self) -> None:
        # Tauri names `index.html` for reasons unrelated to embedding; only a posted
        # `assets/*.js` proves the frontend is inside the binary.
        self.assertFalse(window.inspect(b"index.html").ok)


class MainTests(unittest.TestCase):
    def test_main_passes_on_an_embedded_binary(self) -> None:
        with TemporaryDirectory() as directory:
            binary = Path(directory) / "bleng-desktop-window"
            binary.write_bytes(EMBEDDED)
            self.assertEqual(window.main(["verify", str(binary)]), 0)

    def test_main_fails_with_a_named_reason(self) -> None:
        with TemporaryDirectory() as directory:
            binary = Path(directory) / "bleng-desktop-window"
            binary.write_bytes(DEV_MODE)
            self.assertEqual(window.main(["verify", str(binary)]), 1)

    def test_main_reports_a_missing_binary(self) -> None:
        self.assertEqual(
            window.main(["verify", "/nonexistent/bleng-desktop-window"]), 2
        )


if __name__ == "__main__":
    unittest.main()
