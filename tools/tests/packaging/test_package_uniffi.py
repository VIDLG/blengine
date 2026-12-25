"""Fail-closed component and packaging guards for Apple UniFFI staging."""

from __future__ import annotations

import plistlib
import subprocess
import tempfile
import unittest
from copy import deepcopy
from dataclasses import replace
from itertools import permutations
from pathlib import Path
from unittest.mock import patch

from tools.packaging import apple_uniffi as package
from tools.packaging import fingerprint

ARCHIVES = {
    name: Path("/unused") / name / "libbleng_ffi.a"
    for name in ("ios-device", "ios-simulator", "macos")
}


class AppleInputTests(unittest.TestCase):
    def test_build_targets_and_universal_archive_inputs(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        layout = replace(
            package._package_layout(), target_dir=root / "target", work_root=root
        )
        ios = ("IPHONEOS_DEPLOYMENT_TARGET", "16.0")
        macos = ("MACOSX_DEPLOYMENT_TARGET", "12.0")
        targets = {
            "aarch64-apple-ios": ios,
            "aarch64-apple-ios-sim": ios,
            "x86_64-apple-ios": ios,
            "aarch64-apple-darwin": macos,
            "x86_64-apple-darwin": macos,
        }
        libraries = {}
        for target, deployment in targets.items():
            namespace = "macos-12.0" if deployment == macos else "ios-16.0"
            library = (
                layout.target_dir
                / namespace
                / target
                / "release"
                / layout.static_library_name
            )
            library.parent.mkdir(parents=True)
            library.write_text(target, encoding="utf-8")
            libraries[target] = str(library)
        with patch.object(package, "_run") as run:
            package._build_rust_slices("cargo", layout)
            self.assertCountEqual(
                [call.args[0][-1] for call in run.call_args_list], targets.keys()
            )
            for call in run.call_args_list:
                cmd = call.args[0]
                target = cmd[cmd.index("--target") + 1]
                key, minimum = targets[target]
                env = call.kwargs["env"]
                self.assertEqual(env[key], minimum)
                if targets[target] == macos:
                    self.assertEqual(
                        env["CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG"], "1"
                    )
                    self.assertEqual(
                        env["CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP"], "none"
                    )
                self.assertEqual(
                    Path(call.kwargs["env"]["CARGO_TARGET_DIR"]),
                    Path(libraries[target]).parents[2],
                )
                self.assertIn("native-apple-owner", cmd)
        with patch.object(package, "_run") as run:
            archives = package._create_universal_archives("lipo", layout)
            self.assertEqual(archives.keys(), ARCHIVES.keys())
            self.assertEqual(archives["ios-device"].read_bytes(), b"aarch64-apple-ios")
            self.assertEqual(run.call_count, 2)
            for name, arm, intel in (
                ("ios-simulator", "aarch64-apple-ios-sim", "x86_64-apple-ios"),
                ("macos", "aarch64-apple-darwin", "x86_64-apple-darwin"),
            ):
                run.assert_any_call(
                    [
                        "lipo",
                        "-create",
                        libraries[arm],
                        libraries[intel],
                        "-output",
                        str(archives[name]),
                    ]
                )

        layout.bindings_root.mkdir()
        for name in package._expected_binding_files(layout.components):
            (layout.bindings_root / name).touch()
        with patch.object(package, "_run") as run:
            package._generate_bindings("cargo", layout)
            cmd = run.call_args.args[0]
            self.assertEqual(
                cmd[cmd.index("generate") + 1], libraries["aarch64-apple-ios"]
            )

    def test_deployment_change_separates_dependency_caches(self) -> None:
        layout = package._package_layout()
        mac = package.SLICES["macos"]
        old = replace(mac, deployment=("13.0", "MACOSX_DEPLOYMENT_TARGET"))
        for target in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
            current = layout.archive(mac, target)
            self.assertNotEqual(current, layout.archive(old, target))
            self.assertNotEqual(
                current,
                layout.target_dir / target / "release" / layout.static_library_name,
            )

    def test_swiftpm_index_churn_does_not_mask_source_changes(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(fingerprint, "PROJECT_ROOT", root))
        self.enterContext(patch.dict(fingerprint.PROFILE_INPUTS, {"probe": ("ffi",)}))
        manifest = root / "ffi/apple/Package.swift"
        manifest.parent.mkdir(parents=True)
        rust = root / "ffi/lib.rs"
        for source in (manifest, rust):
            source.write_text("original", encoding="utf-8")
        expected = fingerprint._fingerprint("probe")
        index = manifest.parent / ".build/index-build/db/lock.mdb"
        index.parent.mkdir(parents=True)
        index.write_bytes(b"volatile")
        self.assertEqual(fingerprint._fingerprint("probe"), expected)
        for source in (manifest, rust):
            source.write_text("changed", encoding="utf-8")
            self.assertNotEqual(fingerprint._fingerprint("probe"), expected)
            source.write_text("original", encoding="utf-8")

    def test_declared_profile_inputs_exist_in_project_root(self) -> None:
        for profile in fingerprint.PROFILE_INPUTS:
            digest, files = fingerprint._fingerprint(profile)
            self.assertEqual(len(digest), 64)
            self.assertTrue(files)

    def test_fingerprint_fails_closed_on_unreadable_directory_and_keeps_regular_file_named_build(
        self,
    ) -> None:
        import os

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(fingerprint, "PROJECT_ROOT", root))
        self.enterContext(patch.dict(fingerprint.PROFILE_INPUTS, {"probe": ("src",)}))
        src = root / "src"
        src.mkdir()
        build_file = src / "build"
        build_file.write_text("not-an-ignored-dir", encoding="utf-8")
        ignored_dir = src / ".build"
        ignored_dir.mkdir()
        (ignored_dir / "volatile.db").write_text("ignored", encoding="utf-8")
        _, files = fingerprint._fingerprint("probe")
        self.assertEqual(files, ["src/build"])

        if hasattr(os, "geteuid") and os.geteuid() != 0:
            secret = src / "unreadable"
            secret.mkdir()
            (secret / "a.rs").write_text("fn main() {}", encoding="utf-8")
            secret.chmod(0o000)
            try:
                with self.assertRaisesRegex(
                    fingerprint.FingerprintError, "cannot read fingerprint directory"
                ):
                    fingerprint._fingerprint("probe")
            finally:
                secret.chmod(0o700)


class MacOSDeploymentTests(unittest.TestCase):
    CURRENT = (
        "libbleng_ffi.a(bleng_ffi.o):\nLoad command 1\n"
        "      cmd LC_BUILD_VERSION\n  cmdsize 24\n platform 1\n"
        "    minos 12.0\n      sdk 26.0\n   ntools 0\n"
    )
    LEGACY = (
        "libbleng_ffi.a(std.o):\nLoad command 1\n"
        "      cmd LC_VERSION_MIN_MACOSX\n  cmdsize 16\n"
        "  version 10.12\n      sdk n/a\n"
    )

    def test_checks_full_otool_output_for_each_macos_architecture(self) -> None:
        output = "Archive : libbleng_ffi.a\n" + self.CURRENT + self.LEGACY
        with patch.object(
            package.subprocess,
            "run",
            return_value=subprocess.CompletedProcess([], 0, output, ""),
        ) as run:
            package._validate_macos_deployment("xcrun", ARCHIVES)
        self.assertEqual(
            [call.args[0] for call in run.call_args_list],
            [
                ["xcrun", "otool", "-arch", arch, "-l", str(ARCHIVES["macos"])]
                for arch in ("arm64", "x86_64")
            ],
        )
        for call in run.call_args_list:
            self.assertTrue(call.kwargs["check"])
            self.assertTrue(call.kwargs["capture_output"])

    # Dec 2026 staging mixed current 12.0 objects with cached 13.0 dependencies
    # on both macOS architectures. Keep the incompatible member well past log limits.
    def test_rejects_late_cached_dependency_on_either_architecture(self) -> None:
        stale = self.CURRENT.replace("bleng_ffi.o", "libc.o").replace("12.0", "13.0")
        mixed = self.CURRENT * 12000 + stale + self.LEGACY
        for arch in ("arm64", "x86_64"):
            results = [
                subprocess.CompletedProcess(
                    [], 0, mixed if item == arch else self.CURRENT, ""
                )
                for item in ("arm64", "x86_64")
            ]
            with (
                self.subTest(arch=arch),
                patch.object(package.subprocess, "run", side_effect=results),
                self.assertRaisesRegex(
                    RuntimeError, rf"{arch} .*libc\.o.*13\.0.*12\.0"
                ),
            ):
                package._validate_macos_deployment("xcrun", ARCHIVES)

    def test_compares_full_numeric_versions_in_both_load_commands(self) -> None:
        check = package._check_macos_load_commands
        for version in ("9.10", "11.10.2", "12.0.0"):
            check(self.CURRENT.replace("12.0", version), "arm64", "12.0")
        for version in ("12.0.1", "12.10", "13.0"):
            for block in (self.CURRENT, self.LEGACY):
                data = block.replace("12.0", version).replace("10.12", version)
                with (
                    self.subTest(version=version, data=data),
                    self.assertRaisesRegex(RuntimeError, "exceeds deployment target"),
                ):
                    check(data, "x86_64", "12.0")

    def test_rejects_missing_malformed_or_ambiguous_member_data(self) -> None:
        for data in (
            "",
            "Archive : libbleng_ffi.a\n",
            self.CURRENT + "libbleng_ffi.a(missing.o):\n",
            self.CURRENT + self.CURRENT.replace("minos 12.0", ""),
            self.CURRENT.replace("minos 12.0", "minos 12.0.bad"),
            self.CURRENT.replace("minos 12.0", "minos 12.0.0.1"),
            self.CURRENT.replace("platform 1", "platform 2"),
            self.CURRENT.replace("platform 1", ""),
            self.CURRENT.replace("platform 1", "platform 1\n platform 2"),
            self.CURRENT + "    minos 13.0\n",
            self.LEGACY.replace("version 10.12", "version n/a"),
        ):
            with (
                self.subTest(data=data),
                self.assertRaisesRegex(RuntimeError, "macOS arm64"),
            ):
                package._check_macos_load_commands(data, "arm64", "12.0")

    def test_otool_failure_stops_the_audit(self) -> None:
        with (
            patch.object(
                package.subprocess,
                "run",
                side_effect=subprocess.CalledProcessError(1, "otool"),
            ) as run,
            self.assertRaises(subprocess.CalledProcessError),
        ):
            package._validate_macos_deployment("xcrun", ARCHIVES)
        run.assert_called_once()

    def test_otool_diagnostics_fail_even_with_valid_stdout(self) -> None:
        with (
            patch.object(
                package.subprocess,
                "run",
                return_value=subprocess.CompletedProcess(
                    [], 0, self.CURRENT, "bad archive"
                ),
            ),
            self.assertRaisesRegex(RuntimeError, "otool failed for macOS arm64"),
        ):
            package._validate_macos_deployment("xcrun", ARCHIVES)


class XcframeworkMetadataTests(unittest.TestCase):
    def setUp(self) -> None:
        self.libraries = [
            {
                "SupportedPlatform": "ios",
                "SupportedArchitectures": ["arm64"],
                "LibraryIdentifier": "ios-arm64",
                "LibraryPath": "libbleng_ffi.a",
                "BinaryPath": "libbleng_ffi.a",
                "HeadersPath": "Headers",
            },
            {
                "SupportedPlatformVariant": "simulator",
                "SupportedPlatform": "ios",
                "SupportedArchitectures": ["arm64", "x86_64"],
                "LibraryIdentifier": "ios-arm64_x86_64-simulator",
                "LibraryPath": "libbleng_ffi.a",
                "BinaryPath": "libbleng_ffi.a",
                "HeadersPath": "Headers",
            },
            {
                "SupportedPlatform": "macos",
                "SupportedArchitectures": ["arm64", "x86_64"],
                "LibraryIdentifier": "macos-arm64_x86_64",
                "LibraryPath": "libbleng_ffi.a",
                "BinaryPath": "libbleng_ffi.a",
                "HeadersPath": "Headers",
            },
        ]
        self.info = {
            "XCFrameworkFormatVersion": "1.0",
            "CFBundlePackageType": "XFWK",
            "AvailableLibraries": self.libraries,
            "CustomMetadata": {"z": ["second", "first"], "a": b"opaque"},
        }

    def test_create_canonicalizes_all_slice_permutations(self) -> None:
        expected = plistlib.dumps(self.info, sort_keys=True)
        orders = list(permutations(self.libraries))
        self.assertEqual(len(orders), 6)
        for libraries in orders:
            with (
                self.subTest(order=[lib["LibraryIdentifier"] for lib in libraries]),
                tempfile.TemporaryDirectory() as temp,
            ):
                layout = replace(package._package_layout(), package_root=Path(temp))
                destination = layout.package_root / package.XCFRAMEWORK_NAME
                archives = {
                    name: Path(temp) / name / layout.static_library_name
                    for name in ARCHIVES
                }
                headers = {
                    name: path.parent / "Headers" for name, path in archives.items()
                }
                info = dict(self.info, AvailableLibraries=list(libraries))

                def create(
                    command: list[str],
                    *,
                    output: Path = destination,
                    archives: dict[str, Path] = archives,
                    headers: dict[str, Path] = headers,
                    raw: bytes = plistlib.dumps(info, sort_keys=False),
                ) -> None:
                    self.assertEqual(command[:2], ["xcodebuild", "-create-xcframework"])
                    self.assertEqual(command[-2:], ["-output", str(output)])
                    self.assertEqual(
                        command[2:-2],
                        [
                            arg
                            for name in ARCHIVES
                            for arg in (
                                "-library",
                                str(archives[name]),
                                "-headers",
                                str(headers[name]),
                            )
                        ],
                    )
                    output.mkdir()
                    (output / "Info.plist").write_bytes(raw)

                with patch.object(package, "_run", side_effect=create) as run:
                    self.assertEqual(
                        package._create_xcframework(
                            "xcodebuild", archives, headers, layout
                        ),
                        destination,
                    )
                    run.assert_called_once()
                info_path = destination / "Info.plist"
                self.assertEqual(info_path.read_bytes(), expected)
                self.assertEqual(plistlib.loads(expected), self.info)
                package._canonicalize_xcframework_info(destination)
                self.assertEqual(info_path.read_bytes(), expected)

    def test_rejects_missing_or_thin_slices_and_misplaced_modulemaps(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        info = root / "Info.plist"
        components = ("bleng_core", "bleng_ffi")
        for library in self.libraries:
            namespace = root / library["LibraryIdentifier"] / "Headers/BlengFfiNative"
            namespace.mkdir(parents=True)
            for component in components:
                (namespace / f"{component}FFI.h").touch()
            (namespace / "module.modulemap").write_text(
                package._module_map(components), encoding="utf-8"
            )
        info.write_bytes(plistlib.dumps(self.info))
        package._validate_xcframework(root, components)
        for index in range(3):
            with self.subTest(missing=index):
                libraries = self.libraries.copy()
                libraries.pop(index)
                info.write_bytes(plistlib.dumps({"AvailableLibraries": libraries}))
                with self.assertRaisesRegex(
                    RuntimeError, "unexpected XCFramework slices"
                ):
                    package._validate_xcframework(root, components)
        for arch in ("arm64", "x86_64"):
            libraries = deepcopy(self.libraries)
            libraries[2]["SupportedArchitectures"] = [arch]
            info.write_bytes(plistlib.dumps({"AvailableLibraries": libraries}))
            with self.assertRaisesRegex(RuntimeError, "unexpected XCFramework slices"):
                package._validate_xcframework(root, components)
        info.write_bytes(plistlib.dumps(self.info))
        mac = root / "macos-arm64_x86_64/Headers/BlengFfiNative"
        (mac / "bleng_coreFFI.h").unlink()
        with self.assertRaisesRegex(RuntimeError, "unexpected XCFramework headers"):
            package._validate_xcframework(root, components)
        (mac / "bleng_coreFFI.h").touch()
        (mac / "module.modulemap").write_text("wrong", encoding="utf-8")
        with self.assertRaisesRegex(RuntimeError, "unexpected XCFramework modulemap"):
            package._validate_xcframework(root, components)
        (mac / "module.modulemap").write_text(
            package._module_map(components), encoding="utf-8"
        )
        extra = root / "ios-arm64/extra/BlengFfiNative"
        extra.parent.mkdir()
        mac.rename(extra)
        with self.assertRaisesRegex(
            RuntimeError, "module.modulemap per XCFramework slice"
        ):
            package._validate_xcframework(root, components)

    def test_canonicalization_preserves_metadata_drift(self) -> None:
        cases = (
            (None, "CFBundlePackageType", "changed"),
            (None, "XCFrameworkFormatVersion", "2.0"),
            (None, "CustomMetadata", {"new": True}),
            (0, "LibraryIdentifier", "changed-id"),
            (0, "SupportedPlatform", "changed"),
            (1, "SupportedPlatformVariant", "changed"),
            (1, "SupportedArchitectures", ["x86_64", "arm64"]),
            (0, "LibraryPath", "changed.a"),
            (0, "BinaryPath", "changed.a"),
            (0, "HeadersPath", "ChangedHeaders"),
            (0, "CustomSliceMetadata", {"z": 2, "a": 1}),
        )
        baseline = plistlib.dumps(self.info, sort_keys=True)
        for index, key, value in cases:
            with (
                self.subTest(index=index, key=key),
                tempfile.TemporaryDirectory() as temp,
            ):
                info = deepcopy(self.info)
                target = info if index is None else info["AvailableLibraries"][index]
                target[key] = value
                xcframework = Path(temp)
                info_path = xcframework / "Info.plist"
                info_path.write_bytes(plistlib.dumps(info, sort_keys=False))
                package._canonicalize_xcframework_info(xcframework)
                expected = dict(
                    info,
                    AvailableLibraries=sorted(
                        info["AvailableLibraries"],
                        key=lambda lib: lib["LibraryIdentifier"],
                    ),
                )
                self.assertEqual(plistlib.loads(info_path.read_bytes()), expected)
                self.assertNotEqual(info_path.read_bytes(), baseline)

    def test_canonicalization_rejects_malformed_and_duplicate_identifiers(self) -> None:
        cases = [
            ([], TypeError, "not a dictionary"),
            ({}, TypeError, "no AvailableLibraries array"),
            ({"AvailableLibraries": {}}, TypeError, "no AvailableLibraries array"),
            ({"AvailableLibraries": ["invalid"]}, TypeError, "invalid library entry"),
            ({"AvailableLibraries": [{}]}, TypeError, "invalid LibraryIdentifier"),
        ]
        for identifier in ("", "  ", 1, True, [], {}):
            cases.append(
                (
                    {"AvailableLibraries": [{"LibraryIdentifier": identifier}]},
                    TypeError,
                    "invalid LibraryIdentifier",
                )
            )
        for duplicate in (
            self.libraries[0],
            dict(self.libraries[1], LibraryIdentifier="ios-arm64"),
        ):
            cases.append(
                (
                    dict(self.info, AvailableLibraries=[*self.libraries, duplicate]),
                    RuntimeError,
                    "duplicate XCFramework LibraryIdentifier",
                )
            )
        for info, error, message in cases:
            with self.subTest(info=info), tempfile.TemporaryDirectory() as temp:
                xcframework = Path(temp)
                info_path = xcframework / "Info.plist"
                original = plistlib.dumps(info, sort_keys=False)
                info_path.write_bytes(original)
                with self.assertRaisesRegex(error, message):
                    package._canonicalize_xcframework_info(xcframework)
                self.assertEqual(info_path.read_bytes(), original)


class PackageComponentTests(unittest.TestCase):
    def test_bleng_binding_surface_has_two_components(self) -> None:
        bleng = package._package_layout()
        self.assertEqual(bleng.components, ("bleng_core", "bleng_ffi"))
        self.assertEqual(
            package._expected_binding_files(bleng.components),
            {
                "bleng_core.swift",
                "bleng_coreFFI.h",
                "bleng_coreFFI.modulemap",
                "bleng_ffi.swift",
                "bleng_ffiFFI.h",
                "bleng_ffiFFI.modulemap",
            },
        )
        self.assertEqual(
            package._module_map(bleng.components),
            'module bleng_coreFFI {\n    header "bleng_coreFFI.h"\n    export *\n}\n'
            'module bleng_ffiFFI {\n    header "bleng_ffiFFI.h"\n    export *\n}\n',
        )

    def test_swiftpm_modules_forward_to_namespaced_slice_headers(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            layout = replace(
                package._package_layout(),
                work_root=Path(temp),
                package_root=Path(temp) / "stage",
            )
            layout.bindings_root.mkdir()
            for name in package._expected_binding_files(layout.components):
                (layout.bindings_root / name).write_text(
                    "// generated", encoding="utf-8"
                )
            roots = package._stage_headers(layout)
            self.assertEqual(roots.keys(), ARCHIVES.keys())
            with patch.object(package, "_validate_xcframework"):
                package._write_swift_package(
                    layout.package_root / package.XCFRAMEWORK_NAME, layout
                )

            manifest = (layout.package_root / "Package.swift").read_text(
                encoding="utf-8"
            )
            self.assertIn(".macOS(.v12)", manifest)
            self.assertIn(".iOS(.v16)", manifest)
            self.assertIn('.systemLibrary(name: "BlengFfiModules")', manifest)
            self.assertIn(
                'dependencies: ["BlengFfiNative", "BlengFfiModules"]', manifest
            )
            modules = layout.package_root / "Sources" / "BlengFfiModules"
            for root in roots.values():
                self.assertFalse((root / "module.modulemap").exists())
                namespace = root / package.HEADER_NAMESPACE
                self.assertEqual(
                    (modules / "module.modulemap").read_bytes(),
                    (namespace / "module.modulemap").read_bytes(),
                )
                for header in namespace.glob("*.h"):
                    self.assertEqual(
                        (modules / header.name).read_text(encoding="utf-8"),
                        f"#include <{header.relative_to(root).as_posix()}>\n",
                    )

    def test_xcframework_rejects_duplicate_platform_variant_entries(self) -> None:
        base = [
            {"SupportedPlatform": "ios", "SupportedArchitectures": ["arm64"]},
            {
                "SupportedPlatform": "ios",
                "SupportedPlatformVariant": "simulator",
                "SupportedArchitectures": ["arm64", "x86_64"],
            },
        ]
        cases = (
            base + [base[0].copy()],
            [
                {"SupportedPlatform": "ios", "SupportedArchitectures": ["x86_64"]},
                *base,
            ],
        )
        for libraries in cases:
            with (
                self.subTest(libraries=libraries),
                tempfile.TemporaryDirectory() as temp,
            ):
                xcframework = Path(temp) / "BlengFfiNative.xcframework"
                xcframework.mkdir()
                with (xcframework / "Info.plist").open("wb") as info_file:
                    plistlib.dump({"AvailableLibraries": libraries}, info_file)
                with self.assertRaisesRegex(
                    RuntimeError, "duplicate XCFramework slice"
                ):
                    package._validate_xcframework(xcframework, ("bleng_core",))

    def test_generated_bindings_reject_unknown_component_and_probe(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            layout = package.PackageLayout(
                manifest=Path(temp) / "Cargo.toml",
                target_dir=Path(temp) / "target",
                work_root=Path(temp),
                package_root=Path(temp) / "stage",
                components=("bleng_core", "bleng_ffi"),
                static_library_name="libbleng_ffi.a",
            )
            layout.bindings_root.mkdir()
            for filename in package._expected_binding_files(layout.components):
                (layout.bindings_root / filename).write_text(
                    "// generated", encoding="utf-8"
                )
            package._validate_generated_surface(layout)
            extra = layout.bindings_root / "toy.swift"
            extra.write_text("// unexpected", encoding="utf-8")
            with self.assertRaisesRegex(
                RuntimeError, "unexpected Apple UniFFI binding surface"
            ):
                package._validate_generated_surface(layout)
            extra.unlink()
            (layout.bindings_root / "bleng_ffi.swift").write_text(
                "BlengForeignProbe", encoding="utf-8"
            )
            with self.assertRaisesRegex(RuntimeError, "test-only symbol"):
                package._validate_generated_surface(layout)

    def test_archive_audits_require_universal_macos(self) -> None:
        ios_only = {name: path for name, path in ARCHIVES.items() if name != "macos"}
        layout = package._package_layout()
        with self.assertRaisesRegex(RuntimeError, "unexpected Apple archives"):
            package._validate_architectures("lipo", ios_only)
        with self.assertRaisesRegex(RuntimeError, "unexpected Apple archives"):
            package._validate_component_symbols("nm", ios_only, layout)

        for mac in ("arm64 x86_64", "arm64", "x86_64"):
            results = [
                subprocess.CompletedProcess([], 0, output, "")
                for output in ("arm64", "arm64 x86_64", mac)
            ]
            with (
                self.subTest(mac=mac),
                patch.object(package.subprocess, "run", side_effect=results),
            ):
                if mac == "arm64 x86_64":
                    package._validate_architectures("lipo", ARCHIVES)
                else:
                    with self.assertRaisesRegex(
                        RuntimeError, "unexpected macos architectures"
                    ):
                        package._validate_architectures("lipo", ARCHIVES)

    def test_macos_symbol_audit_checks_each_architecture_independently(self) -> None:
        layout = package._package_layout()
        retention = "".join(
            f"{sym}\n" for sym in sorted(package.REQUIRED_RETENTION_SYMBOLS)
        )
        core = "_ffi_bleng_core_uniffi_contract_version\n"
        ffi = "_ffi_bleng_ffi_uniffi_contract_version\n"

        def inspect(cmd, **kwargs):
            symbols = retention + core + ffi
            if (
                cmd[-1] == str(ARCHIVES["macos"])
                and cmd[cmd.index("-arch") + 1] == arch
            ):
                symbols = retention + remaining
            return subprocess.CompletedProcess(cmd, 0, symbols, "")

        for arch in ("arm64", "x86_64"):
            for remaining in (core, ffi):
                with (
                    self.subTest(arch=arch, remaining=remaining),
                    patch.object(package.subprocess, "run", side_effect=inspect),
                    self.assertRaisesRegex(
                        RuntimeError, f"unexpected macos UniFFI components .*{arch}"
                    ),
                ):
                    package._validate_component_symbols("nm", ARCHIVES, layout)

    def test_archive_symbols_are_exactly_the_selected_components(self) -> None:
        archive = ARCHIVES
        bleng = package._package_layout()

        def check(symbols: str, layout: package.PackageLayout) -> None:
            with patch.object(
                package.subprocess,
                "run",
                return_value=subprocess.CompletedProcess([], 0, symbols, ""),
            ):
                package._validate_component_symbols("nm", archive, layout)

        retention_symbols = tuple(
            f"{sym}\n" for sym in sorted(package.REQUIRED_RETENTION_SYMBOLS)
        )
        component_symbols = (
            "_uniffi_bleng_core_checksum_func_x\n",
            "_uniffi_bleng_ffi_checksum_func_z\n",
        )
        all_components = "".join(retention_symbols + component_symbols)
        check(all_components, bleng)
        for missing in retention_symbols:
            with (
                self.subTest(missing_retention=missing.strip()),
                self.assertRaisesRegex(
                    RuntimeError, "missing required retention symbols"
                ),
            ):
                check(all_components.replace(missing, ""), bleng)
        for missing in component_symbols:
            with (
                self.subTest(missing=missing),
                self.assertRaisesRegex(
                    RuntimeError, "unexpected ios-device UniFFI components"
                ),
            ):
                check(all_components.replace(missing, ""), bleng)
        for extra in (
            "_uniffi_toy_checksum_func_z",
            "_uniffi_bleng_extra_fn_constructor_owner_new",
            "_ffi_toy_uniffi_contract_version",
            "_ffi_toy_rustbuffer_alloc",
            "_ffi_toy_rust_future_poll_void",
        ):
            with (
                self.subTest(extra=extra),
                self.assertRaisesRegex(
                    RuntimeError, "unexpected ios-device UniFFI components"
                ),
            ):
                check(all_components + extra + "\n", bleng)
        for extra in ("_uniffi_toy_unknown_export", "_ffi_toy_unknown_export"):
            with (
                self.subTest(unrecognized=extra),
                self.assertRaisesRegex(
                    RuntimeError, "unexpected ios-device UniFFI symbol"
                ),
            ):
                check(all_components + extra + "\n", bleng)
        for probe in (
            "_uniffi_bleng_ffi_foreignprobe_x",
            "_uniffi_bleng_ffi_fn_method_blengforeignprobe_run",
            "_uniffi_bleng_ffi_checksum_method_asyncprobe_run",
            "_uniffi_bleng_core_fn_func_ffi_test_harness_run",
            "_uniffi_bleng_ffi_async_spike_run",
            "_bleng_ffi_test_non_uniffi_export",
        ):
            with (
                self.subTest(probe=probe),
                self.assertRaisesRegex(RuntimeError, "test-only UniFFI symbols"),
            ):
                check(all_components + probe + "\n", bleng)
        with (
            patch.object(
                package.subprocess,
                "run",
                return_value=subprocess.CompletedProcess(
                    [], 1, all_components, "nm: unknown failure"
                ),
            ),
            self.assertRaisesRegex(RuntimeError, "nm failed"),
        ):
            package._validate_component_symbols("nm", archive, bleng)
        with patch.object(
            package.subprocess,
            "run",
            return_value=subprocess.CompletedProcess(
                [], 1, all_components, "nm: Unknown attribute kind (105)\n"
            ),
        ):
            package._validate_component_symbols("nm", archive, bleng)

    def test_header_symbol_parity_checks_every_exported_uniffi_symbol(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            layout = replace(package._package_layout(), work_root=Path(temp))
            layout.bindings_root.mkdir()
            (layout.bindings_root / "bleng_coreFFI.h").write_text(
                "uint32_t ffi_bleng_core_uniffi_contract_version(void);\n",
                encoding="utf-8",
            )
            (layout.bindings_root / "bleng_ffiFFI.h").write_text(
                "uint32_t ffi_bleng_ffi_uniffi_contract_version(void);\n"
                "uint16_t uniffi_bleng_ffi_checksum_func_open(void);\n",
                encoding="utf-8",
            )
            expected = package._header_uniffi_symbols(layout)
            self.assertEqual(
                expected,
                {
                    "_ffi_bleng_core_uniffi_contract_version",
                    "_ffi_bleng_ffi_uniffi_contract_version",
                    "_uniffi_bleng_ffi_checksum_func_open",
                },
            )
            base = "".join(
                f"{sym}\n"
                for sym in sorted(package.REQUIRED_RETENTION_SYMBOLS | expected)
            )
            with patch.object(
                package.subprocess,
                "run",
                return_value=subprocess.CompletedProcess([], 0, base, ""),
            ):
                package._validate_component_symbols(
                    "nm", ARCHIVES, layout, expected_symbols=expected
                )
            with (
                patch.object(
                    package.subprocess,
                    "run",
                    return_value=subprocess.CompletedProcess(
                        [],
                        0,
                        base.replace("_uniffi_bleng_ffi_checksum_func_open\n", ""),
                        "",
                    ),
                ),
                self.assertRaisesRegex(
                    RuntimeError, "unexpected ios-device UniFFI symbol surface"
                ),
            ):
                package._validate_component_symbols(
                    "nm", ARCHIVES, layout, expected_symbols=expected
                )
            with (
                patch.object(
                    package.subprocess,
                    "run",
                    return_value=subprocess.CompletedProcess(
                        [],
                        0,
                        base + "_uniffi_bleng_ffi_checksum_func_extra\n",
                        "",
                    ),
                ),
                self.assertRaisesRegex(
                    RuntimeError, "unexpected ios-device UniFFI symbol surface"
                ),
            ):
                package._validate_component_symbols(
                    "nm", ARCHIVES, layout, expected_symbols=expected
                )

    def test_archive_components_use_generated_symbol_family_boundaries(self) -> None:
        layout = package._package_layout()
        retention = "".join(
            f"{sym}\n" for sym in sorted(package.REQUIRED_RETENTION_SYMBOLS)
        )
        for suffix in (
            "fn_constructor_owner_new",
            "uniffi_contract_version",
            "rustbuffer_alloc",
            "rust_future_poll_void",
        ):
            prefix = "_uniffi_" if suffix.startswith("fn_") else "_ffi_"
            lines = [
                f"{prefix}{component}_{suffix}\n" for component in layout.components
            ]
            for missing in (None, *lines):
                symbols = retention + "".join(line for line in lines if line != missing)
                with (
                    self.subTest(suffix=suffix, missing=missing),
                    patch.object(
                        package.subprocess,
                        "run",
                        return_value=subprocess.CompletedProcess([], 0, symbols, ""),
                    ),
                ):
                    if missing is None:
                        package._validate_component_symbols("nm", ARCHIVES, layout)
                    else:
                        with self.assertRaisesRegex(
                            RuntimeError, "unexpected ios-device UniFFI components"
                        ):
                            package._validate_component_symbols("nm", ARCHIVES, layout)


if __name__ == "__main__":
    unittest.main()
