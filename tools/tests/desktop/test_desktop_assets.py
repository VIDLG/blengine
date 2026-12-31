"""Unit tests for the dashboard build fingerprint."""

from __future__ import annotations

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from tools.desktop import assets as desktop_assets


def write(root: Path, relative: str, text: str = "x") -> None:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class FingerprintTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)
        for ui in desktop_assets.UIS:
            for relative in ui.inputs:
                if (desktop_assets.PROJECT_ROOT / relative).is_dir():
                    write(self.root, f"{relative}/index.ts")
                else:
                    write(self.root, relative)
            write(self.root, f"{ui.root}/dist/index.html", "<html></html>")

    def status(self) -> str:
        return desktop_assets.freshness(self.root).status

    def test_a_stamped_build_is_fresh(self) -> None:
        _ = desktop_assets.stamp(self.root)
        self.assertEqual(self.status(), "fresh")

    def test_a_changed_input_is_stale_and_named(self) -> None:
        _ = desktop_assets.stamp(self.root)
        write(
            self.root, "frontends/dashboard/src/index.ts", "export const changed = 1;\n"
        )
        result = desktop_assets.freshness(self.root)
        self.assertEqual(result.status, "stale")
        self.assertIn("changed=", result.detail)
        self.assertIn("frontends/dashboard/src/index.ts", result.detail)

    def test_an_added_source_is_stale(self) -> None:
        _ = desktop_assets.stamp(self.root)
        write(self.root, "frontends/dashboard/src/pages/New.tsx")
        result = desktop_assets.freshness(self.root)
        self.assertEqual(result.status, "stale")
        self.assertIn("added=", result.detail)

    def test_shared_workbench_source_only_invalidates_dashboard(self) -> None:
        for ui in desktop_assets.UIS:
            _ = desktop_assets.stamp(self.root, ui)
        write(self.root, "frontends/workbench-ui/README.md")
        self.assertEqual(self.status(), "fresh")
        for relative in ("src/Scan.tsx", "src/Details.tsx", "package.json"):
            with self.subTest(relative=relative):
                path = f"frontends/workbench-ui/{relative}"
                write(self.root, path, "changed")
                result = desktop_assets.freshness(self.root)
                self.assertEqual(result.status, "stale")
                self.assertIn(path, result.detail)
                _ = desktop_assets.stamp(self.root)
        self.assertEqual(
            desktop_assets.freshness(self.root, desktop_assets.QUICKSTART).status,
            "fresh",
        )

    def test_a_removed_source_is_stale(self) -> None:
        _ = desktop_assets.stamp(self.root)
        (self.root / "frontends/dashboard/src/index.ts").unlink()
        result = desktop_assets.freshness(self.root)
        self.assertEqual(result.status, "stale")
        self.assertIn("removed=", result.detail)

    def test_an_unstamped_build_is_unverifiable(self) -> None:
        self.assertEqual(self.status(), "unverifiable")

    def test_a_missing_build_is_absent(self) -> None:
        (self.root / "frontends/dashboard/dist/index.html").unlink()
        self.assertEqual(self.status(), "absent")

    def test_a_missing_declared_input_cannot_be_stamped(self) -> None:
        (self.root / "frontends/dashboard/index.html").unlink()
        with self.assertRaises(desktop_assets.MissingInput):
            _ = desktop_assets.stamp(self.root)
        self.assertEqual(self.status(), "unverifiable")

    def test_finder_metadata_is_not_an_input(self) -> None:
        _ = desktop_assets.stamp(self.root)
        write(self.root, "frontends/dashboard/src/.DS_Store")
        self.assertEqual(self.status(), "fresh")

    def test_stamping_twice_is_deterministic(self) -> None:
        path, _ = desktop_assets.stamp(self.root)
        first = path.read_text(encoding="utf-8")
        _ = desktop_assets.stamp(self.root)
        self.assertEqual(path.read_text(encoding="utf-8"), first)

    def test_every_registered_ui_names_inputs_that_exist(self) -> None:
        # A typo in the registry would otherwise silence the staleness check for that app.
        for ui in desktop_assets.UIS:
            for relative in ui.inputs:
                with self.subTest(ui=ui.name, input=relative):
                    self.assertTrue((desktop_assets.PROJECT_ROOT / relative).exists())

    def test_each_ui_stamps_its_own_build(self) -> None:
        for ui in desktop_assets.UIS:
            path, _ = desktop_assets.stamp(self.root, ui)
            self.assertEqual(
                path, self.root / ui.root / "dist" / desktop_assets.STAMP_NAME
            )
        # Editing one UI's source makes that UI stale and leaves the other fresh.
        write(self.root, "examples/tauri-quickstart/ui/src/index.ts", "changed\n")
        self.assertEqual(
            desktop_assets.freshness(self.root, desktop_assets.QUICKSTART).status,
            "stale",
        )
        self.assertEqual(
            desktop_assets.freshness(self.root, desktop_assets.DASHBOARD).status,
            "fresh",
        )


if __name__ == "__main__":
    unittest.main()
