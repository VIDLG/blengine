"""Exercise package isolation and failure handling without Flutter or Xcode."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.packaging import dist
from tools.packaging import flutter_apple_smoke as smoke
from tools.tests.packaging.release_fixtures import write_release_apple


class FlutterAppleSmokeTests(unittest.TestCase):
    def setUp(self) -> None:
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = base / "dist"
        source = base / "plugin"
        for name in dist.PUB_REQUIRED_FILES:
            file = source / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text("fixture", encoding="utf-8")
        (source / "pubspec.yaml").write_text(
            f"name: flutter_bleng\nversion: {dist._default_version()}\n",
            encoding="utf-8",
        )
        (source / "macos/flutter_bleng/Package.swift").write_text(
            'let package = Package(name: "flutter_bleng", targets: ['
            '.binaryTarget(name: "BlengFfiNative", path: "apple/BlengFfiNative.xcframework")])',
            encoding="utf-8",
        )
        self.pub = dist.package_pub(source, self.root)
        self.apple = dist.package_swiftpm(
            write_release_apple(base / "apple"), self.root
        )
        self.run_command = self.enterContext(patch.object(subprocess, "run"))

    def test_offline_app_checks_both_bundles_against_the_archive(self) -> None:
        builds, checks = [], []

        def inspect(command, *, cwd, env, check, stdin):
            self.assertTrue(check)
            self.assertEqual(stdin, subprocess.DEVNULL)
            self.assertNotIn("BLENG_MACOS_DYLIB", env)
            self.assertNotIn("BLENG_FFI_LIBRARY_PATH", env)
            self.assertNotIn("DYLD_INSERT_LIBRARIES", env)
            scratch = Path(env["HOME"]).parent
            self.assertFalse(scratch.is_relative_to(dist.PROJECT_ROOT))
            self.assertTrue(cwd.is_relative_to(scratch))
            plugin = scratch / "flutter_bleng"
            if "create" in command:
                self.assertIn("--no-pub", command)
                (scratch / smoke.APP_NAME / "lib").mkdir(parents=True)
            elif "pub" in command:
                self.assertIn("--offline", command)
                self.assertIn(
                    "path: ../flutter_bleng", (cwd / "pubspec.yaml").read_text()
                )
                library = (
                    plugin
                    / "macos/flutter_bleng/apple/BlengFfiNative.xcframework/macos-arm64_x86_64/libfake.a"
                )
                self.assertEqual(library.read_bytes(), b"static library")
            elif "build" in command:
                self.assertIn("--no-pub", command)
                builds.append(command[-1])
            else:
                self.assertIn("--check", command)
                self.assertEqual(
                    command[command.index("--generated-dir") + 1],
                    plugin / "lib/src/generated",
                )
                self.assertEqual(
                    command[command.index("--output") + 1].read_bytes(), b"fixture"
                )
                checks.append(command[command.index("--macos-app") + 1].parent.name)

        self.run_command.side_effect = inspect
        with patch.dict(
            os.environ,
            BLENG_MACOS_DYLIB="bad",
            BLENG_FFI_LIBRARY_PATH="bad",
            DYLD_INSERT_LIBRARIES="bad",
        ):
            smoke.smoke(self.root)
        self.assertEqual(builds, ["--debug", "--release"])
        self.assertEqual(checks, ["Debug", "Release"])
        self.assertFalse(self.run_command.call_args.kwargs["cwd"].exists())

    def test_tampered_packages_fail_before_flutter(self) -> None:
        library = (
            self.apple.manifest.parent
            / "swiftpm/BlengFfi/BlengFfiNative.xcframework/macos-arm64_x86_64/libfake.a"
        )
        for file in (library, self.pub.tarball):
            with self.subTest(file=file):
                original = file.read_bytes()
                file.write_bytes(b"changed")
                with self.assertRaises(dist.PackageError):
                    smoke.smoke(self.root)
                file.write_bytes(original)
        self.run_command.assert_not_called()

    def test_tool_failure_stops_and_cleans_up(self) -> None:
        self.run_command.side_effect = subprocess.CalledProcessError(1, "flutter")
        with self.assertRaises(subprocess.CalledProcessError):
            smoke.smoke(self.root)
        self.run_command.assert_called_once()
        self.assertFalse(self.run_command.call_args.kwargs["cwd"].exists())
