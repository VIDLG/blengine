"""Check the packaged SwiftPM build without requiring Xcode."""

import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.packaging import apple_smoke, dist
from tools.tests.support.packaging import write_swift_package


class AppleSmokeTests(unittest.TestCase):
    def setUp(self) -> None:
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = base / "dist-apple"
        stage = write_swift_package(
            base / "stage",
            slices=("ios-arm64", "ios-arm64_x86_64-simulator", "macos-arm64_x86_64"),
        )
        dist.package_swiftpm(stage, self.root)
        self.package = (
            self.root / "bleng-apple" / dist._default_version() / "swiftpm" / "BlengFfi"
        )
        self.build = self.enterContext(patch.object(subprocess, "run"))

    def test_builds_an_isolated_package_and_propagates_failure(self) -> None:
        destinations = []

        def inspect(cmd, *, cwd, env, check):
            self.assertTrue(check)
            self.assertFalse(cwd.is_relative_to(dist.PROJECT_ROOT))
            self.assertFalse(cwd.is_relative_to(self.root))
            self.assertEqual(
                (cwd / "Package.swift").read_bytes(),
                (self.package / "Package.swift").read_bytes(),
            )
            self.assertEqual(cmd[0], "xcodebuild")
            self.assertEqual(cmd[-1], "build")
            destinations.append(cmd[cmd.index("-destination") + 1])
            self.assertIn("CODE_SIGNING_ALLOWED=NO", cmd)
            self.assertIn("-skipPackageUpdates", cmd)
            self.assertIn("-disableAutomaticPackageResolution", cmd)
            derived = Path(cmd[cmd.index("-derivedDataPath") + 1])
            self.assertFalse(derived.exists())
            for key in ("HOME", "CFFIXED_USER_HOME", "TMPDIR"):
                self.assertEqual(Path(env[key]).parent, derived.parent)
            derived.mkdir()
            if destinations[-1] == "generic/platform=macOS":
                raise subprocess.CalledProcessError(65, cmd)

        self.build.side_effect = inspect
        with self.assertRaises(subprocess.CalledProcessError):
            apple_smoke.smoke(self.root)
        self.assertEqual(
            destinations, ["generic/platform=iOS Simulator", "generic/platform=macOS"]
        )
        self.assertFalse(self.build.call_args.kwargs["cwd"].exists())
        self.assertFalse((self.package / ".swiftpm").exists())

    def test_simulator_failure_stops_before_macos(self) -> None:
        self.build.side_effect = subprocess.CalledProcessError(65, "xcodebuild")
        with self.assertRaises(subprocess.CalledProcessError):
            apple_smoke.smoke(self.root)
        self.build.assert_called_once()
        self.assertIn("generic/platform=iOS Simulator", self.build.call_args.args[0])

    def test_changed_manifest_fails_before_xcodebuild(self) -> None:
        (self.package / "Package.swift").write_text("changed", encoding="utf-8")
        with self.assertRaisesRegex(dist.PackageError, "Package.swift changed"):
            apple_smoke.smoke(self.root)
        self.build.assert_not_called()
