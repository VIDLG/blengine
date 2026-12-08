"""Verify structured version bumping never corrupts third-party lockfile entries."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from tools.packaging import bump_version as bv

PROJECT_ROOT = Path(__file__).resolve().parents[3]


class BumpVersionTests(unittest.TestCase):
    def test_rejects_non_semver_strings(self) -> None:
        for bad in ("v0.1.2", "0.1", "0.1.2-rc1", ""):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                bv.bump_version(bad)

    def test_bumping_updates_owned_declarations_and_preserves_third_party_lockfiles(
        self,
    ) -> None:
        current = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
        files_to_copy = {
            "VERSION",
            *bv.JSON_MANIFESTS,
            *bv.NPM_LOCKFILES,
            *(rel for rel, _ in bv.CARGO_MANIFESTS),
            *bv.CARGO_LOCKFILES,
            *bv.PUBSPEC_MANIFESTS,
            *bv.PUBSPEC_LOCKFILES,
            *(rel for rel, _, _ in bv.ANCHORED_PATTERNS),
        }
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            for rel in files_to_copy:
                src = PROJECT_ROOT / rel
                dst = root / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, dst)

            # Seed a synthetic third-party npm lockfile package carrying the EXACT current repo
            # version string to prove `bump_version` never touches `node_modules/*`.
            host_lock = root / "tests/consumers/react-native-bleng/package-lock.json"
            lock_data = json.loads(host_lock.read_text(encoding="utf-8"))
            lock_data["packages"]["node_modules/synthetic-third-party"] = {
                "version": current,
                "resolved": f"https://registry.npmjs.org/synthetic-third-party/-/synthetic-third-party-{current}.tgz",
                "integrity": "sha512-synthetic==",
            }
            host_lock.write_text(
                json.dumps(lock_data, indent=2) + "\n", encoding="utf-8"
            )

            changed = bv.bump_version("9.8.7", root=root)
            self.assertIn("VERSION", changed)
            self.assertEqual(
                (root / "VERSION").read_text(encoding="utf-8").strip(), "9.8.7"
            )

            # Idempotence & check_version_sync: zero drift after bump.
            self.assertEqual(bv.bump_version("9.8.7", root=root), [])
            self.assertEqual(bv.check_version_sync(root=root), [])

            # Any single file left behind at an old version is reported by check_version_sync
            # without mutating disk.
            drifted_file = root / "Cargo.toml"
            before_bytes = drifted_file.read_bytes()
            drifted_file.write_text(
                drifted_file.read_text(encoding="utf-8").replace(
                    'version = "9.8.7"', 'version = "0.0.1"'
                ),
                encoding="utf-8",
            )
            with_drift = drifted_file.read_bytes()
            self.assertEqual(bv.check_version_sync(root=root), ["Cargo.toml"])
            self.assertEqual(drifted_file.read_bytes(), with_drift)
            drifted_file.write_bytes(before_bytes)

            after_lock = json.loads(host_lock.read_text(encoding="utf-8"))
            self.assertEqual(after_lock["version"], "9.8.7")
            self.assertEqual(after_lock["packages"][""]["version"], "9.8.7")
            self.assertEqual(
                after_lock["packages"]["../../../integrations/react-native-bleng"][
                    "version"
                ],
                "9.8.7",
            )
            # Third-party dependency MUST still carry `current`, never `9.8.7`!
            tp = after_lock["packages"]["node_modules/synthetic-third-party"]
            self.assertEqual(tp["version"], current)
            self.assertIn(f"-{current}.tgz", tp["resolved"])


if __name__ == "__main__":
    unittest.main()
