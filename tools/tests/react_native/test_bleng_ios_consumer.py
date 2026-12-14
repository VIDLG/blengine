"""Unit tests for the SwiftPM formal React Native iOS consumer build owner."""

from __future__ import annotations

import json
import os
import plistlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.react_native import ios_consumer as consumer
from tools.react_native import ios_device_build


def _seed_formal_tree(root: Path) -> dict[str, Path]:
    host = root / "tests/consumers/react-native-bleng"
    ios = host / "ios"
    pkg = host / "node_modules/@blengine/react-native-bleng"
    staged = root / ".work/staged/apple-bleng"
    files = {
        ios / "BlengHost.xcodeproj/project.pbxproj": "// project\n",
        ios / "BlengHostNativeTests/BlengHostNativeTests.swift": "import XCTest\n",
        pkg / "package.json": json.dumps(
            {"name": "@blengine/react-native-bleng", "version": "0.2.0"}
        ),
        pkg
        / "Package.swift": 'let package = Package(name: "BlengReactNative", targets: [.binaryTarget(name: "BlengFfiNative", path: "apple/BlengFfiNative.xcframework"), .target(name: "BlengReactNative", dependencies: [.product(name: "ReactHeaders", package: "ReactNative")])])\n',
        pkg / "apple/BlengFfiNative.xcframework/Info.plist": "<plist/>\n",
        pkg / "ios/NativeBlengBridge.h": "// h\n",
        pkg / "ios/NativeBlengBridge.mm": "// mm\n",
        pkg / "cpp/generated/bleng_ffi.cpp": "// ffi\n",
        pkg / "cpp/generated/bleng_core.cpp": "// core\n",
        host / "node_modules/react-native/package.json": json.dumps(
            {"name": "react-native", "version": "0.89.0"}
        ),
        host / "node_modules/react-native/scripts/setup-apple-spm.js": "// spm\n",
        ios
        / "build/generated/autolinking/Package.swift": 'let package = Package(name: "Autolinked", dependencies: [.package(name: "BlengReactNative", path: "libs/BlengReactNative")])\n',
        ios
        / "build/xcframeworks/Package.swift": 'let package = Package(name: "ReactNative")\n',
    }
    for rel in consumer.STAGED_FILES:
        files[staged / rel] = "stub\n"
    for path, content in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    return {
        "HOST_ROOT": host,
        "IOS_ROOT": ios,
        "FORMAL_PACKAGE_ROOT": pkg,
        "FORMAL_PACKAGE_SWIFT": pkg / "Package.swift",
        "FORMAL_SPM_IMAGE": pkg / "apple/BlengFfiNative.xcframework",
        "RN_STAGED_ROOT": staged,
        "XCODE_ENV_LOCAL": ios / ".xcode.env.local",
        "HOST_XCODEPROJ": ios / "BlengHost.xcodeproj",
        "HOST_PROJECT": ios / "BlengHost.xcodeproj/project.pbxproj",
        "SPM_SETUP_SCRIPT": host
        / "node_modules/react-native/scripts/setup-apple-spm.js",
        "SPM_AUTOLINKING_MANIFEST": ios / "build/generated/autolinking/Package.swift",
        "SPM_XCFRAMEWORKS_MANIFEST": ios / "build/xcframeworks/Package.swift",
        "HOST_DERIVED_DATA": ios / "build/simulator-derived",
        "NATIVE_TEST_SOURCE": ios / "BlengHostNativeTests/BlengHostNativeTests.swift",
        "SPM_LOG": root / ".work/logs/spm.log",
        "BUILD_LOCK": root / ".work/lock/spm-build.lock",
        "HOST_LOG": root / ".work/logs/host.log",
        "DEVICE_DERIVED_DATA": ios / "build/device-derived",
        "DEVICE_LOG": root / ".work/logs/device.log",
    }


class BlengIosConsumerSwiftpmTests(unittest.TestCase):
    def test_device_manifest_matches_current_host_and_built_sdk(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            products = Path(directory)
            app = products / "Debug-iphoneos/BlengHost.app"
            app.mkdir(parents=True)
            (app / "Info.plist").write_bytes(
                plistlib.dumps({"DTSDKName": "iphoneos27.2"})
            )
            for stale in (
                "PreviousHost_iphoneos27.2",
                "BlengHost_iphoneos26.0",
                "BlengHost_iphonesimulator27.2",
            ):
                (products / f"{stale}-arm64.xctestrun").touch()
            self.assertIsNone(ios_device_build._device_manifest(app))
            expected = products / "BlengHost_iphoneos27.2-arm64.xctestrun"
            expected.touch()
            self.assertEqual(ios_device_build._device_manifest(app), expected)

    def test_ordinary_build_syncs_spm_offline_and_builds_xcodeproj(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            paths = _seed_formal_tree(Path(scratch))
            commands: list[list[str]] = []

            def fake_run(command: list[str], **kwargs: object) -> None:
                commands.append(command)
                if "xcodebuild" in command[0]:
                    products = (
                        paths["HOST_DERIVED_DATA"]
                        / "Build/Products/Debug-iphonesimulator"
                    )
                    for rel in (
                        "BlengHost.app/BlengHost",
                        "BlengHostNativeTests.xctest/BlengHostNativeTests",
                    ):
                        target = products / rel
                        target.parent.mkdir(parents=True, exist_ok=True)
                        target.write_bytes(b"macho")

            with (
                patch.multiple(consumer, **paths),
                patch.object(consumer.platform, "system", return_value="Darwin"),
                patch.object(
                    consumer,
                    "_require_executable",
                    side_effect=lambda name: f"/usr/bin/{name}",
                ),
                patch.object(consumer, "_run", side_effect=fake_run),
            ):
                consumer.build(refresh_spm=False)

            self.assertEqual(len(commands), 2)
            spm_cmd, xcode_cmd = commands
            self.assertEqual(
                spm_cmd,
                [
                    "/usr/bin/node",
                    str(paths["SPM_SETUP_SCRIPT"]),
                    "update",
                    "--yes",
                    "--download",
                    "skip",
                ],
            )
            self.assertIn("-project", xcode_cmd)
            self.assertNotIn("-workspace", xcode_cmd)
            self.assertIn(str(paths["HOST_XCODEPROJ"]), xcode_cmd)
            self.assertIn("-only-testing:BlengHostNativeTests", xcode_cmd)
            self.assertEqual(
                paths["XCODE_ENV_LOCAL"].read_text(encoding="utf-8"),
                "export NODE_BINARY=/usr/bin/node\n",
            )

    def test_refresh_spm_enables_auto_download_policy(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            paths = _seed_formal_tree(Path(scratch))
            commands: list[list[str]] = []

            def fake_run(command: list[str], **kwargs: object) -> None:
                commands.append(command)
                if "xcodebuild" in command[0]:
                    products = (
                        paths["HOST_DERIVED_DATA"]
                        / "Build/Products/Debug-iphonesimulator"
                    )
                    for rel in (
                        "BlengHost.app/BlengHost",
                        "BlengHostNativeTests.xctest/BlengHostNativeTests",
                    ):
                        target = products / rel
                        target.parent.mkdir(parents=True, exist_ok=True)
                        target.write_bytes(b"macho")

            with (
                patch.multiple(consumer, **paths),
                patch.object(consumer.platform, "system", return_value="Darwin"),
                patch.object(
                    consumer,
                    "_require_executable",
                    side_effect=lambda name: f"/usr/bin/{name}",
                ),
                patch.object(consumer, "_run", side_effect=fake_run),
            ):
                consumer.build(refresh_spm=True)

            self.assertEqual(
                commands[0][-2:],
                ["--download", "auto"],
            )

    def test_validate_formal_spm_package_rejects_missing_autolinked_module(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            paths = _seed_formal_tree(Path(scratch))
            paths["SPM_AUTOLINKING_MANIFEST"].write_text(
                'let package = Package(name: "Autolinked")\n', encoding="utf-8"
            )
            with (
                patch.multiple(consumer, **paths),
                self.assertRaisesRegex(
                    consumer.BlengIOSConsumerError, "BlengReactNative"
                ),
            ):
                consumer.validate_formal_spm_package()

    def test_missing_staged_namespaced_header_is_refused_before_sync(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            paths = _seed_formal_tree(Path(scratch))
            os.unlink(
                paths["RN_STAGED_ROOT"]
                / "BlengFfiNative.xcframework/ios-arm64/Headers/BlengFfiNative/module.modulemap"
            )
            with (
                patch.multiple(consumer, **paths),
                patch.object(consumer.platform, "system", return_value="Darwin"),
                self.assertRaisesRegex(consumer.BlengIOSConsumerError, "incomplete"),
            ):
                consumer.build()

    def test_signed_bundle_id_expands_wildcard_and_preserves_explicit(self) -> None:
        self.assertEqual(
            consumer.signed_bundle_id({"application_identifier": "dev.blengine.*"}),
            "dev.blengine.bleng-rn-host",
        )
        self.assertEqual(
            consumer.signed_bundle_id(
                {"application_identifier": "dev.blengine.custom"}
            ),
            "dev.blengine.custom",
        )


if __name__ == "__main__":
    unittest.main()
