"""Unit tests for the `dist/` package builder (no pnpm, no network, no real tarball source)."""

from __future__ import annotations

import contextlib
import io
import json
import os
import plistlib
import shutil
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

from tools.packaging import dist as package_dist
from tools.tests.packaging.release_fixtures import write_release_apple
from tools.tests.support.maven import write_maven_repo
from tools.tests.support.packaging import (
    read_tar_text,
    write_swift_package,
    write_tarball,
)


def declared(**overrides: object) -> dict:
    document = {
        "name": "@blengine/example",
        "version": "1.2.3",
        "main": "index.ts",
        "files": ["index.ts", "ios/"],
    }
    document.update(overrides)
    return document


def clean_tree() -> dict[str, str]:
    return {
        "package.json": json.dumps(declared()),
        "LICENSE": "MIT\n",
        "index.ts": "export {}\n",
        "ios/Package.swift": 'let package = Package(name: "X")\n',
    }


class CheckTreeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp())

    def put(self, name: str, content: str = "x\n") -> None:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def test_a_clean_tree_passes(self) -> None:
        self.put("package.json", json.dumps(declared()))
        self.put("index.ts")
        self.put("ios/Package.swift", 'let package = Package(name: "X")\n')
        self.assertEqual(package_dist.check_tree(self.root), [])

    def test_copy_file_cow_creates_an_isolated_copy(self) -> None:
        self.put("source.bin", "original\n")
        source = self.root / "source.bin"
        destination = self.root / "clone.bin"
        package_dist.copy_file_cow(source, destination)
        self.assertEqual(destination.read_text(encoding="utf-8"), "original\n")
        destination.write_text("mutated\n", encoding="utf-8")
        self.assertEqual(source.read_text(encoding="utf-8"), "original\n")

    def test_tool_output_directories_are_refused(self) -> None:
        for directory in (
            "node_modules/pkg",
            "android/.cxx/debug",
            "android/.kotlin/sessions",
            "site/api",
            ".build/db",
        ):
            with self.subTest(directory=directory):
                (self.root / directory).mkdir(parents=True, exist_ok=True)
                violations = package_dist.check_tree(self.root)
                self.assertTrue(violations)
                self.assertIn("tool output shipped", violations[0])

    def test_a_build_file_must_not_carry_an_absolute_path(self) -> None:
        self.put("ios/Package.swift", 'path: "/Users/someone/repo"\n')
        violations = package_dist.check_tree(self.root)
        self.assertEqual(len(violations), 1)
        self.assertIn("absolute path in build-facing file", violations[0])

    def test_a_build_file_must_not_reach_back_into_the_checkout(self) -> None:
        self.put("android/build.gradle", "url = '../../../../.work/staged/maven'\n")
        violations = package_dist.check_tree(self.root)
        self.assertEqual(len(violations), 2)  # `.work/` and `/../../`

    def test_prose_files_may_describe_a_checkout_path(self) -> None:
        # A README explaining where the staging lives is documentation, not a build input.
        self.put("README.md", "the fixtures live in `.work/staged/`\n")
        self.assertEqual(package_dist.check_tree(self.root), [])

    def test_a_gradle_file_that_is_not_a_cache_passes(self) -> None:
        self.put("android/build.gradle", "dependencies { }\n")
        self.assertEqual(package_dist.check_tree(self.root), [])

    def test_host_filesystem_metadata_is_refused(self) -> None:
        # A Finder visit must never change what ships: these files are not package content.
        self.put(".DS_Store", "finder\n")
        self.put("Sources/.DS_Store", "finder\n")
        self.put("__MACOSX/._thing", "resource fork\n")
        violations = package_dist.check_tree(self.root)
        self.assertEqual(len(violations), 3)
        for violation in violations:
            self.assertIn("host filesystem metadata shipped", violation)


class EntryPointTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp())
        (self.root / "package").mkdir()

    def test_a_missing_main_is_named(self) -> None:
        (self.root / "package" / "LICENSE").write_text("MIT\n", encoding="utf-8")
        missing = package_dist._required_entry_points(self.root, declared())
        self.assertIn("main entry point missing: index.ts", missing)

    def test_a_missing_license_is_named(self) -> None:
        (self.root / "package" / "index.ts").write_text("export {}\n", encoding="utf-8")
        (self.root / "package" / "ios").mkdir()
        (self.root / "package" / "ios" / "Package.swift").write_text(
            "x\n", encoding="utf-8"
        )
        self.assertEqual(
            package_dist._required_entry_points(self.root, declared()),
            ["required file missing: LICENSE"],
        )

    def test_an_allowlist_entry_that_matched_nothing_is_named(self) -> None:
        (self.root / "package" / "LICENSE").write_text("MIT\n", encoding="utf-8")
        (self.root / "package" / "index.ts").write_text("export {}\n", encoding="utf-8")
        missing = package_dist._required_entry_points(self.root, declared())
        self.assertEqual(missing, ["`files` entry matched nothing: ios/"])

    def test_a_fully_materialized_package_has_no_gaps(self) -> None:
        (self.root / "package" / "LICENSE").write_text("MIT\n", encoding="utf-8")
        (self.root / "package" / "index.ts").write_text("export {}\n", encoding="utf-8")
        (self.root / "package" / "ios").mkdir()
        (self.root / "package" / "ios" / "Package.swift").write_text(
            "x\n", encoding="utf-8"
        )
        self.assertEqual(package_dist._required_entry_points(self.root, declared()), [])


class VerifyPackageTests(unittest.TestCase):
    def setUp(self) -> None:
        self.dist = Path(tempfile.mkdtemp())
        self.directory = self.dist / "@blengine/example" / "1.2.3"
        self.directory.mkdir(parents=True)
        self.tarball = self.directory / "blengine-example-1.2.3.tgz"

    def publish(
        self, files: dict[str, str] | None = None, **manifest_overrides: object
    ) -> None:
        write_tarball(self.tarball, clean_tree() if files is None else files)
        manifest = {
            "name": "@blengine/example",
            "version": "1.2.3",
            "private": True,
            "tarball": self.tarball.name,
            "sha256": package_dist.sha256(self.tarball),
            "bytes": self.tarball.stat().st_size,
            "entries": 3,
            "unpacked_bytes": 1,
            "packer": "pnpm pack",
            "source": "integrations/react-native-bleng",
            "git_rev": None,
            "git_dirty": True,
        }
        manifest.update(manifest_overrides)
        (self.directory / "manifest.json").write_text(
            json.dumps(manifest), encoding="utf-8"
        )

    def test_a_matching_package_verifies(self) -> None:
        self.publish()
        manifest = package_dist.verify_package(self.directory)
        self.assertEqual(manifest["name"], "@blengine/example")

    def test_a_tampered_tarball_is_refused(self) -> None:
        self.publish()
        self.tarball.write_bytes(self.tarball.read_bytes() + b"\0")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(self.directory)
        self.assertIn("sha256 does not match", str(raised.exception))

    def test_a_manifest_naming_another_package_is_refused(self) -> None:
        self.publish(name="@blengine/other")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(self.directory)
        self.assertIn("package name", str(raised.exception))

    def test_cache_content_in_the_tarball_fails_verification(self) -> None:
        files = clean_tree()
        files["android/.cxx/debug/obj.o"] = "x\n"
        self.publish(files)
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(self.directory)
        self.assertIn("tool output shipped", str(raised.exception))


class PackageTests(unittest.TestCase):
    def setUp(self) -> None:
        self.source = Path(tempfile.mkdtemp())
        (self.source / "package.json").write_text(
            json.dumps(declared(private=True)), encoding="utf-8"
        )
        self.dist = Path(tempfile.mkdtemp())

    def runner_writing(self, files: dict[str, str] | None = None):
        calls: list[list[str]] = []

        def runner(command: list[str], **_kwargs: object) -> None:
            calls.append(command)
            destination = Path(command[command.index("--pack-destination") + 1])
            write_tarball(
                destination / "blengine-example-1.2.3.tgz", files or clean_tree()
            )

        runner.calls = calls  # type: ignore[attr-defined]
        return runner

    def test_a_package_lands_under_its_npm_name_and_version(self) -> None:
        packed = package_dist.package_npm(
            self.source, self.dist, runner=self.runner_writing()
        )
        self.assertEqual(
            packed.tarball.parent, self.dist / "@blengine/example" / "1.2.3"
        )
        self.assertEqual(packed.tarball.name, "blengine-example-1.2.3.tgz")
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        self.assertEqual(manifest["name"], "@blengine/example")
        self.assertEqual(manifest["version"], "1.2.3")
        self.assertTrue(manifest["private"])
        self.assertEqual(manifest["entries"], 4)
        self.assertGreater(manifest["unpacked_bytes"], 0)

    def test_package_npm_injects_repository_license_when_missing(self) -> None:
        files = clean_tree()
        files.pop("LICENSE")
        packed = package_dist.package_npm(
            self.source, self.dist, runner=self.runner_writing(files)
        )
        self.assertEqual(
            read_tar_text(packed.tarball, "package/LICENSE"),
            (package_dist.PROJECT_ROOT / "LICENSE").read_text(encoding="utf-8"),
        )
        verified = package_dist.verify_package(packed.manifest.parent)
        self.assertEqual(verified["name"], "@blengine/example")

    def test_the_manifest_is_reproducible_without_a_timestamp(self) -> None:
        first = package_dist.package_npm(
            self.source, self.dist, runner=self.runner_writing()
        )
        second = package_dist.package_npm(
            self.source, self.dist, runner=self.runner_writing()
        )
        self.assertEqual(first.manifest.read_bytes(), second.manifest.read_bytes())
        manifest = json.loads(first.manifest.read_text(encoding="utf-8"))
        for forbidden in ("time", "created", "created_at", "timestamp"):
            self.assertNotIn(forbidden, manifest)

    def test_a_violating_package_is_refused_and_leaves_nothing_behind(self) -> None:
        files = clean_tree()
        files["android/.cxx/obj.o"] = "x\n"
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_npm(
                self.source, self.dist, runner=self.runner_writing(files)
            )
        self.assertIn("tool output shipped", str(raised.exception))
        leftovers = list((self.dist / "@blengine/example" / "1.2.3").glob("*.tgz"))
        self.assertEqual(leftovers, [])

    def test_a_missing_pnpm_is_named(self) -> None:
        def no_pnpm(_command: list[str], **_kwargs: object) -> None:
            raise FileNotFoundError("pnpm")

        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_npm(self.source, self.dist, runner=no_pnpm)
        self.assertIn("pnpm is not on PATH", str(raised.exception))


class DiscoverCoordinatesTests(unittest.TestCase):
    def test_coordinates_come_from_the_path_itself(self) -> None:
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(
            repo,
            [
                ("dev.blengine", "bleng", "0.0.0"),
                ("dev.blengine", "bleng-extra", "0.0.0"),
            ],
        )
        found = {
            coordinate.label for coordinate in package_dist.discover_coordinates(repo)
        }
        self.assertEqual(
            found, {"dev.blengine:bleng:0.0.0", "dev.blengine:bleng-extra:0.0.0"}
        )

    def test_a_pom_that_disagrees_with_its_directory_is_refused(self) -> None:
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        (repo / "dev/blengine/bleng/0.0.0/other-0.0.0.pom").write_text(
            "<project/>\n", encoding="utf-8"
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.discover_coordinates(repo)
        self.assertIn("expected bleng-0.0.0.pom", str(raised.exception))


class PackageMavenTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo_a = Path(tempfile.mkdtemp())
        self.repo_b = Path(tempfile.mkdtemp())
        self.dist = Path(tempfile.mkdtemp())
        write_maven_repo(self.repo_a, [("dev.blengine", "bleng-extra", "0.0.0")])
        write_maven_repo(self.repo_b, [("dev.blengine", "bleng", "0.0.0")])

    def test_two_repositories_merge_into_one_local_repository(self) -> None:
        packed = package_dist.package_maven([self.repo_a, self.repo_b], self.dist)
        self.assertEqual(packed.kind, "maven")
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        self.assertEqual(manifest["kind"], "maven")
        self.assertEqual(
            {coordinate["artifact"] for coordinate in manifest["coordinates"]},
            {"bleng-extra", "bleng"},
        )
        payload = packed.manifest.parent / manifest["payload"]
        self.assertTrue(
            (payload / "dev/blengine/bleng/0.0.0/bleng-0.0.0.aar").is_file()
        )
        self.assertTrue(
            (payload / "dev/blengine/bleng-extra/0.0.0/bleng-extra-0.0.0.pom").is_file()
        )
        package_dist.verify_package(packed.manifest.parent)

    def test_staging_leftovers_at_the_repository_root_are_not_shipped(self) -> None:
        markers = (".bleng-fingerprint.json", ".blehub-fingerprint.json")
        for marker in markers:
            (self.repo_a / marker).write_text("{}\n", encoding="utf-8")
        packed = package_dist.package_maven([self.repo_a], self.dist)
        payload = packed.manifest.parent / "repo"
        for marker in markers:
            self.assertFalse((payload / marker).exists())

    def test_host_metadata_in_staging_is_not_shipped(self) -> None:
        (self.repo_a / ".DS_Store").write_text("finder\n", encoding="utf-8")
        coordinate = self.repo_a / "dev/blengine/bleng-extra/0.0.0"
        (coordinate / ".DS_Store").write_text("finder\n", encoding="utf-8")

        packed = package_dist.package_maven([self.repo_a, self.repo_b], self.dist)
        payload = packed.manifest.parent / "repo"
        self.assertEqual(list(payload.rglob(".DS_Store")), [])
        package_dist.verify_package(packed.manifest.parent)

    def test_one_dist_directory_holds_one_version(self) -> None:
        write_maven_repo(self.repo_b, [("dev.blengine", "bleng", "0.0.1")])
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_maven([self.repo_a, self.repo_b], self.dist)
        self.assertIn("one dist package holds one version", str(raised.exception))

    def test_a_missing_staging_repository_names_the_prerequisite(self) -> None:
        missing = Path(tempfile.mkdtemp()) / "absent"
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_maven([missing], self.dist)
        self.assertIn("Android staging recipe", str(raised.exception))

    def test_a_staged_group_that_differs_from_the_package_name_is_refused(self) -> None:
        # A group rename is a source change plus a rebuild; a stale staging tree must fail loudly
        # instead of publishing the old coordinates under a new package name.
        stale = Path(tempfile.mkdtemp())
        write_maven_repo(stale, [("dev.blehub", "bleng", "0.0.0")])
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_maven([stale], self.dist)
        self.assertIn("rebuild the native staging", str(raised.exception))

    def test_two_repositories_publishing_the_same_artifact_is_ambiguous(self) -> None:
        write_maven_repo(self.repo_b, [("dev.blengine", "bleng-extra", "0.0.0")])
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_maven([self.repo_a, self.repo_b], self.dist)
        self.assertIn("same artifact", str(raised.exception))

    def test_a_tampered_aar_fails_verification(self) -> None:
        packed = package_dist.package_maven([self.repo_a, self.repo_b], self.dist)
        aar = packed.manifest.parent / "repo/dev/blengine/bleng/0.0.0/bleng-0.0.0.aar"
        aar.write_bytes(b"changed")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(packed.manifest.parent)
        self.assertIn("sha256 mismatch", str(raised.exception))

    def test_a_file_outside_its_coordinate_path_fails_verification(self) -> None:
        packed = package_dist.package_maven([self.repo_a], self.dist)
        manifest_path = packed.manifest
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        payload = manifest_path.parent / manifest["payload"]
        stray = payload / "stray"
        stray.mkdir()
        moved = stray / "bleng-extra-0.0.0.aar"
        moved.write_bytes(
            (
                payload / "dev/blengine/bleng-extra/0.0.0/bleng-extra-0.0.0.aar"
            ).read_bytes()
        )
        manifest["coordinates"][0]["files"][0]["path"] = "stray/bleng-extra-0.0.0.aar"
        manifest["coordinates"][0]["files"][0]["sha256"] = package_dist.sha256(moved)
        manifest["coordinates"][0]["files"][0]["bytes"] = moved.stat().st_size
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(manifest_path.parent)
        self.assertIn("not under the coordinate path", str(raised.exception))

        # Dot-dot traversal inside the coordinate prefix must also be refused.
        manifest["coordinates"][0]["files"][0]["path"] = (
            "dev/blengine/bleng-extra/0.0.0/../../../../stray/bleng-extra-0.0.0.aar"
        )
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(manifest_path.parent)
        self.assertIn("not under the coordinate path", str(raised.exception))

    def test_an_unknown_kind_is_refused(self) -> None:
        directory = self.dist / "weird/0.0.0"
        directory.mkdir(parents=True)
        (directory / "manifest.json").write_text(
            json.dumps({"kind": "zip"}), encoding="utf-8"
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(directory)
        self.assertIn("unknown manifest kind", str(raised.exception))


class SwiftPmTests(unittest.TestCase):
    def setUp(self) -> None:
        self.source = Path(tempfile.mkdtemp())
        self.dist = Path(tempfile.mkdtemp())

    def staged(self) -> None:
        write_swift_package(
            self.source,
            "BlengFfi",
            framework="BlengFfiNative.xcframework",
            slices=("ios-arm64", "ios-arm64_x86_64-simulator"),
        )

    def test_the_manifest_is_parsed_not_evaluated(self) -> None:
        self.staged()
        pkg = package_dist.read_swift_package(self.source)
        self.assertEqual(pkg.name, "BlengFfi")
        self.assertEqual(
            pkg.binary_targets,
            (("BlengFfiNative", "BlengFfiNative.xcframework"),),
        )

    def test_a_missing_binary_target_is_refused(self) -> None:
        write_swift_package(self.source, "BlengFfi", framework=None)
        (self.source / "Package.swift").write_text(
            'let package = Package(\n    name: "BlengFfi",\n    targets: [\n'
            '        .binaryTarget(name: "Missing", path: "Missing.xcframework")\n    ]\n)\n',
            encoding="utf-8",
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        self.assertIn("is not next to Package.swift", str(raised.exception))

    def test_a_framework_without_a_library_slice_is_refused(self) -> None:
        write_swift_package(
            self.source,
            "BlengFfi",
            framework="BlengFfiNative.xcframework",
            slices=(),
        )
        (self.source / "BlengFfiNative.xcframework" / "ios-arm64").mkdir(parents=True)
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        self.assertIn("no architecture slice", str(raised.exception))

    def test_the_package_carries_manifest_frameworks_and_sources_but_no_swiftpm_cache(
        self,
    ) -> None:
        self.staged()
        packed = package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        payload = packed.manifest.parent / "swiftpm"
        self.assertTrue((payload / "BlengFfi/Package.swift").is_file())
        self.assertTrue((payload / "BlengFfi/Sources/BlengFfi/source.swift").is_file())
        self.assertFalse((payload / "BlengFfi/.swiftpm").exists())
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        self.assertEqual(manifest["kind"], "swiftpm")
        frameworks = manifest["package"]["binary_targets"]
        self.assertEqual(len(frameworks), 1)
        self.assertEqual(
            {one["identifier"] for one in frameworks[0]["slices"]},
            {"ios-arm64", "ios-arm64_x86_64-simulator"},
        )
        package_dist.verify_package(packed.manifest.parent)

    def test_host_metadata_in_a_swiftpm_directory_is_not_shipped(self) -> None:
        self.staged()
        (self.source / "Sources/BlengFfi/.DS_Store").write_text("finder\n", "utf-8")
        (self.source / ".DS_Store").write_text("finder\n", "utf-8")
        (self.source / ".bleng-fingerprint.json").write_text(
            '{"profile":"apple-bleng"}\n', "utf-8"
        )
        (self.source / "BlengFfi.flavor").write_text("bleng\n", "utf-8")

        packed = package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        payload = packed.manifest.parent / "swiftpm"
        self.assertEqual(list(payload.rglob(".DS_Store")), [])
        self.assertEqual(list(payload.rglob(".bleng-fingerprint.json")), [])
        self.assertEqual(list(payload.rglob("*.flavor")), [])
        package_dist.verify_package(packed.manifest.parent)

    def test_a_manifest_edited_after_packing_fails_verification(self) -> None:
        self.staged()
        packed = package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        manifest_file = packed.manifest.parent / "swiftpm/BlengFfi/Package.swift"
        manifest_file.write_text(
            manifest_file.read_text(encoding="utf-8") + "// edited\n", encoding="utf-8"
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(packed.manifest.parent)
        self.assertIn(
            "Package.swift changed since it was packed", str(raised.exception)
        )

    def test_a_missing_slice_fails_verification(self) -> None:
        self.staged()
        packed = package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        shutil.rmtree(
            packed.manifest.parent
            / "swiftpm/BlengFfi/BlengFfiNative.xcframework/ios-arm64_x86_64-simulator"
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(packed.manifest.parent)
        self.assertIn("slices", str(raised.exception))

    def test_missing_files_map_fails_swiftpm_verification(self) -> None:
        self.staged()
        packed = package_dist.package_swiftpm(self.source, self.dist, version="0.0.0")
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        del manifest["package"]["files"]
        packed.manifest.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_package(packed.manifest.parent)
        self.assertIn("missing files map", str(raised.exception))


class DistPackagesTests(unittest.TestCase):
    """A package lives at a known depth; a stray `manifest.json` in a payload is not one."""

    def setUp(self) -> None:
        self.dist = Path(tempfile.mkdtemp())

    def manifest(self, relative: str) -> None:
        directory = self.dist / relative
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "manifest.json").write_text("{}", encoding="utf-8")

    def test_only_two_or_three_levels_under_dist_are_packages(self) -> None:
        self.manifest("bleng-android/0.0.1")
        self.manifest(
            "@blengine/bleng-core/0.0.0"
        )  # retired cache from an earlier checkout
        self.manifest("@blengine/tauri-bleng/0.0.1")
        self.manifest("bleng-apple/0.0.1/swiftpm/BlengFfi")
        self.manifest("weird/1.0.0/repo")
        self.manifest("release/0.0.1")
        self.assertEqual(
            [
                path.relative_to(self.dist).as_posix()
                for path in package_dist.dist_packages(self.dist)
            ],
            ["@blengine/tauri-bleng/0.0.1", "bleng-android/0.0.1"],
        )


class VerifyCommandTests(unittest.TestCase):
    def setUp(self) -> None:
        self.empty = Path(tempfile.mkdtemp())

    def invoke(self, *arguments: str) -> int:
        with (
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            return package_dist.main(["verify", str(self.empty), *arguments])

    def test_an_empty_dist_is_a_failure_by_default(self) -> None:
        self.assertEqual(self.invoke(), 1)

    def test_allow_empty_lets_a_fresh_checkout_pass_the_gate(self) -> None:
        self.assertEqual(self.invoke("--allow-empty"), 0)


class ReleaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self.dist = Path(tempfile.mkdtemp())
        # One npm package and one archive-only package, which is what a release has to cover.
        self.npm = self.dist / "@blengine/tauri-bleng" / "1.2.3"
        self.npm.mkdir(parents=True)
        files = clean_tree()
        files["package.json"] = json.dumps(declared(name="@blengine/tauri-bleng"))
        write_tarball(self.npm / "blengine-tauri-bleng-1.2.3.tgz", files)
        (self.npm / "manifest.json").write_text(
            json.dumps(
                {
                    "kind": "npm",
                    "name": "@blengine/tauri-bleng",
                    "version": "1.2.3",
                    "tarball": "blengine-tauri-bleng-1.2.3.tgz",
                }
            ),
            encoding="utf-8",
        )
        self.native = self.dist / "bleng-android" / "1.2.3"
        (self.native / "repo/dev/blengine/bleng/1.2.3").mkdir(parents=True)
        (self.native / "repo/dev/blengine/bleng/1.2.3/bleng-1.2.3.pom").write_text(
            "<project/>\n", "utf-8"
        )
        (self.native / "manifest.json").write_text(
            json.dumps(
                {
                    "kind": "maven",
                    "name": "bleng-android",
                    "version": "1.2.3",
                    "payload": "repo",
                    "coordinates": [
                        {
                            "group": "dev.blengine",
                            "artifact": "bleng",
                            "version": "1.2.3",
                            "files": [],
                        }
                    ],
                }
            ),
            encoding="utf-8",
        )

    def test_one_version_per_release(self) -> None:
        extra = self.dist / "bleng-apple" / "1.2.4"
        extra.mkdir(parents=True)
        (extra / "manifest.json").write_text(
            json.dumps(
                {
                    "kind": "swiftpm",
                    "name": "bleng-apple",
                    "version": "1.2.4",
                    "payload": "swiftpm",
                }
            ),
            "utf-8",
        )
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.build_release(self.dist)
        self.assertIn("one release holds one version", str(raised.exception))

    def test_each_package_becomes_one_asset_with_checksums(self) -> None:
        release = package_dist.build_release(self.dist)
        self.assertEqual(release.name, "1.2.3")
        self.assertTrue((release / "tauri-bleng-1.2.3.tgz").is_file())
        self.assertTrue((release / "bleng-android-maven-1.2.3.tar.gz").is_file())
        sums = (release / "SHA256SUMS").read_text("utf-8").splitlines()
        # Two package assets + the machine-readable index; every listed file is checked.
        self.assertEqual(len(sums), 3)
        names = []
        for line in sums:
            digest, name = line.split("  ", 1)
            names.append(name)
            self.assertEqual(digest, package_dist.sha256(release / name))
        self.assertEqual(names[-1], "release.json")
        report = (release / "RELEASE.md").read_text("utf-8")
        self.assertIn("sha256sum -c SHA256SUMS", report)
        self.assertIn("dev.blengine:bleng:1.2.3", report)

    def test_verification_rejects_unlisted_release_attachments(self) -> None:
        release = package_dist.build_release(self.dist)
        for name in (
            "blengine-bleng-core-1.2.3.tgz",
            "bleng-apple-1.2.3-swiftpm.tar.gz",
        ):
            with self.subTest(name=name):
                extra = release / name
                extra.write_bytes(b"old attachment")
                with self.assertRaisesRegex(
                    package_dist.PackageError, "unlisted release files"
                ):
                    package_dist.verify_release(self.dist)
                extra.unlink()

    def test_the_release_index_is_machine_readable(self) -> None:
        release = package_dist.build_release(self.dist)
        index = json.loads((release / "release.json").read_text("utf-8"))
        self.assertEqual(index["schema"], 1)
        self.assertEqual(index["version"], "1.2.3")
        entries = {entry["asset"]: entry for entry in index["assets"]}
        native = entries["bleng-android-maven-1.2.3.tar.gz"]
        self.assertEqual(native["kind"], "maven")
        self.assertEqual(native["package"], "bleng-android")
        self.assertEqual(native["extract_to"], "repo")
        self.assertEqual(native["coordinates"], ["dev.blengine:bleng:1.2.3"])
        self.assertEqual(
            native["sha256"], package_dist.sha256(release / native["asset"])
        )
        npm = entries["tauri-bleng-1.2.3.tgz"]
        self.assertEqual(npm["kind"], "npm")
        self.assertNotIn("extract_to", npm)

    def test_the_asset_suffix_names_the_ecosystem_and_the_table_says_what_is_inside(
        self,
    ) -> None:
        release = package_dist.build_release(self.dist)
        # `repo` alone reads as "source repository" on a Release page; the suffix is the ecosystem.
        self.assertFalse((release / "bleng-android-1.2.3-repo.tar.gz").exists())
        report = (release / "RELEASE.md").read_text("utf-8")
        self.assertIn("| `bleng-android-maven-1.2.3.tar.gz` | maven |", report)
        # The table answers "which coordinate does this archive carry?" without opening it.
        self.assertIn("| dev.blengine:bleng |", report)
        # Only the ecosystems actually present get a consuming snippet.
        self.assertIn("Android — `settings.gradle.kts`", report)
        self.assertNotIn("pod install", report)
        self.assertNotIn("tar xzf bleng-apple", report)

    def test_archives_are_reproducible(self) -> None:
        first = package_dist.build_release(self.dist)
        first_sums = (first / "SHA256SUMS").read_text("utf-8")
        second = package_dist.build_release(self.dist)
        self.assertEqual(first_sums, (second / "SHA256SUMS").read_text("utf-8"))

    def test_an_archive_does_not_depend_on_its_file_name(self) -> None:
        # `GzipFile` embeds the destination name unless told not to; two names for one payload must
        # still hash the same, otherwise integrity would describe the file name, not the content.
        source = self.dist / "bleng-android/1.2.3/repo"
        here = Path(tempfile.mkdtemp()) / "one.tar.gz"
        there = Path(tempfile.mkdtemp()) / "two.tar.gz"
        package_dist._deterministic_tarball(source, here)
        package_dist._deterministic_tarball(source, there)
        self.assertEqual(here.read_bytes(), there.read_bytes())

    def test_swiftpm_release_emits_deterministic_xcframework_zip(self) -> None:
        source = Path(tempfile.mkdtemp())
        write_release_apple(source)
        package_dist.package_swiftpm(
            source, self.dist, name="bleng-apple", version="1.2.3"
        )

        first = package_dist.build_release(self.dist)
        zip_path = first / "BlengFfiNative-1.2.3.xcframework.zip"
        self.assertTrue(zip_path.is_file())
        first_bytes = zip_path.read_bytes()
        with zipfile.ZipFile(zip_path) as archive:
            names = archive.namelist()
        self.assertIn("BlengFfiNative.xcframework/ios-arm64/libfake.a", names)
        index = json.loads((first / "release.json").read_text("utf-8"))
        entries = {entry["asset"]: entry for entry in index["assets"]}
        xcf = entries["BlengFfiNative-1.2.3.xcframework.zip"]
        self.assertEqual(xcf["kind"], "xcframework")
        self.assertEqual(xcf["binary_target"], "BlengFfiNative")
        self.assertEqual(xcf["sha256"], package_dist.sha256(zip_path))

        report = (first / "RELEASE.md").read_text("utf-8")
        self.assertIn("iOS and macOS — SwiftPM", report)
        self.assertNotIn("CocoaPods", report)
        self.assertFalse(list(first.glob("*swiftpm.tar.gz")))
        self.assertNotIn("swiftpm", {entry["kind"] for entry in entries.values()})
        self.assertIn("tauri-plugin-bleng", report)
        self.assertIn("bleng:default", report)
        self.assertIn("apple-backend", report)
        self.assertIn("v1.2.3/integrations/tauri-plugin-bleng", report)
        self.assertIn(xcf["sha256"], report)
        package_dist.verify_release(self.dist)

        second = package_dist.build_release(self.dist)
        self.assertEqual(
            first_bytes,
            (second / "BlengFfiNative-1.2.3.xcframework.zip").read_bytes(),
        )

    def test_render_release_swiftpm_manifest_rewrites_local_binary_target(self) -> None:
        manifest = """let package = Package(
    targets: [
        .binaryTarget(
            name: "BlengFfiNative",
            path: "apple/BlengFfiNative.xcframework"
        ),
    ]
)
"""
        checksum = "a" * 64
        rendered = package_dist.render_release_swiftpm_manifest(
            manifest,
            binary_target="BlengFfiNative",
            url="https://example.invalid/BlengFfiNative-0.0.1.xcframework.zip",
            checksum=checksum,
        )
        self.assertNotIn('path: "apple/BlengFfiNative.xcframework"', rendered)
        self.assertIn(
            'url: "https://example.invalid/BlengFfiNative-0.0.1.xcframework.zip",',
            rendered,
        )
        self.assertIn(f'checksum: "{checksum}"', rendered)
        with self.assertRaises(package_dist.PackageError):
            package_dist.render_release_swiftpm_manifest(
                rendered,
                binary_target="BlengFfiNative",
                url="https://example.invalid/other.zip",
                checksum="b" * 64,
            )

    def test_release_staleness_is_absent_before_the_first_export(self) -> None:
        self.assertEqual(package_dist.stale_release(self.dist), ("absent", []))

    def test_release_staleness_tracks_the_exported_tree(self) -> None:
        package_dist.build_release(self.dist)
        self.assertEqual(package_dist.stale_release(self.dist), ("fresh", []))

        (self.dist / "release/1.2.3/RELEASE.md").write_text("edited\n", "utf-8")
        verdict, reasons = package_dist.stale_release(self.dist)
        self.assertEqual(verdict, "stale")
        self.assertIn("changed:RELEASE.md", reasons)

    def test_a_changed_package_makes_the_release_stale(self) -> None:
        package_dist.build_release(self.dist)
        pom = (
            self.dist
            / "bleng-android/1.2.3/repo/dev/blengine/bleng/1.2.3/bleng-1.2.3.pom"
        )
        pom.write_text("<project/>\n<extra/>\n", "utf-8")

        verdict, reasons = package_dist.stale_release(self.dist)
        self.assertEqual(verdict, "stale")
        self.assertIn("changed:bleng-android-maven-1.2.3.tar.gz", reasons)

    def test_an_archive_extracts_under_its_payload_name(self) -> None:
        release = package_dist.build_release(self.dist)
        with tarfile.open(release / "bleng-android-maven-1.2.3.tar.gz") as archive:
            names = archive.getnames()
        self.assertIn("repo/dev/blengine/bleng/1.2.3/bleng-1.2.3.pom", names)

    def test_verification_accepts_a_fresh_export(self) -> None:
        package_dist.build_release(self.dist)
        self.assertEqual(
            package_dist.verify_release(self.dist), {"releases": 1, "assets": 2}
        )

    def test_verification_is_absent_without_an_export(self) -> None:
        self.assertEqual(
            package_dist.verify_release(self.dist), {"releases": 0, "assets": 0}
        )

    def test_a_same_size_asset_change_fails_release_verification(self) -> None:
        release = package_dist.build_release(self.dist)
        asset = release / "bleng-android-maven-1.2.3.tar.gz"
        original = asset.read_bytes()
        asset.write_bytes(original[:-1] + bytes([original[-1] ^ 0xFF]))
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_release(self.dist)
        self.assertIn("sha256 does not match the index", str(raised.exception))

    def test_a_checksum_file_that_omits_the_index_is_refused(self) -> None:
        release = package_dist.build_release(self.dist)
        sums = release / "SHA256SUMS"
        lines = [
            line
            for line in sums.read_text("utf-8").splitlines()
            if "release.json" not in line
        ]
        sums.write_text("\n".join(lines) + "\n", "utf-8")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_release(self.dist)
        self.assertIn("does not list exactly the release files", str(raised.exception))

    def test_an_export_without_packages_is_an_orphan(self) -> None:
        package_dist.build_release(self.dist)
        shutil.rmtree(self.dist / "@blengine")
        shutil.rmtree(self.dist / "bleng-android")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_release(self.dist)
        self.assertIn("release export without packages", str(raised.exception))

    def test_an_export_of_another_version_is_refused(self) -> None:
        release = package_dist.build_release(self.dist)
        release.rename(release.parent / "9.9.9")
        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_release(self.dist)
        self.assertIn("does not match the packed version", str(raised.exception))

    def test_a_version_bump_drops_the_old_export(self) -> None:
        old = self.dist / "release/0.0.9"
        old.mkdir(parents=True)
        (old / "stale.txt").write_text("old\n", "utf-8")

        release = package_dist.build_release(self.dist)
        self.assertEqual(release.name, "1.2.3")
        self.assertFalse(old.exists())

    def test_a_leftover_export_is_stale_not_absent(self) -> None:
        package_dist.build_release(self.dist)
        (self.dist / "release/0.0.9").mkdir()

        verdict, reasons = package_dist.stale_release(self.dist)
        self.assertEqual(verdict, "stale")
        self.assertIn("stale-export:0.0.9", reasons)

    def test_two_exports_are_refused_with_an_actionable_message(self) -> None:
        package_dist.build_release(self.dist)
        (self.dist / "release/0.0.9").mkdir()

        with self.assertRaises(package_dist.PackageError) as raised:
            package_dist.verify_release(self.dist)
        self.assertIn("re-run `just package::release`", str(raised.exception))


class StaleTests(unittest.TestCase):
    """A package is stale when its recorded inputs would pack to a different payload now."""

    def setUp(self) -> None:
        self.source = Path(tempfile.mkdtemp())
        (self.source / "package.json").write_text(
            json.dumps(declared()), encoding="utf-8"
        )
        self.dist = Path(tempfile.mkdtemp())
        self.fresh_tarball = self.tarball("fresh", clean_tree())
        changed = clean_tree()
        changed["index.ts"] = "export const added = 1\n"
        self.changed_tarball = self.tarball("changed", changed)

    def tarball(self, name: str, files: dict[str, str]) -> Path:
        path = Path(tempfile.mkdtemp()) / f"{name}.tgz"
        write_tarball(path, files)
        return path

    def npm_runner(self, tarball: Path):
        """A deterministic `pnpm pack`: copies a pre-built tarball (no clock in the bytes)."""

        def runner(command: list[str], **_kwargs: object) -> None:
            destination = Path(command[command.index("--pack-destination") + 1])
            shutil.copyfile(tarball, destination / "blengine-example-1.2.3.tgz")

        return runner

    def npm_package(self) -> Path:
        packed = package_dist.package_npm(
            self.source, self.dist, runner=self.npm_runner(self.fresh_tarball)
        )
        return packed.manifest.parent

    def test_an_unchanged_input_is_fresh(self) -> None:
        directory = self.npm_package()
        self.assertEqual(
            package_dist.stale_package(
                directory, runner=self.npm_runner(self.fresh_tarball)
            ),
            ("fresh", []),
        )

    def test_a_changed_payload_is_stale_and_named(self) -> None:
        directory = self.npm_package()
        verdict, reasons = package_dist.stale_package(
            directory, runner=self.npm_runner(self.changed_tarball)
        )
        self.assertEqual(verdict, "stale")
        # Content, not the container: a different `.tgz` header is not a different package.
        self.assertEqual(reasons, ["changed:package/index.ts"])

    def test_a_maven_package_is_stale_once_a_staged_artifact_changes(self) -> None:
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        packed = package_dist.package_maven([repo], self.dist)
        self.assertEqual(package_dist.stale_package(packed.manifest.parent)[0], "fresh")

        aar = repo / "dev/blengine/bleng/0.0.0/bleng-0.0.0.aar"
        aar.write_bytes(b"rebuilt")
        (repo / "dev/blengine/bleng/0.0.0/bleng-0.0.0.aar.sha256").write_text(
            package_dist.sha256(aar), encoding="utf-8"
        )
        verdict, reasons = package_dist.stale_package(packed.manifest.parent)
        self.assertEqual(verdict, "stale")
        self.assertIn("changed:repo/dev/blengine/bleng/0.0.0/bleng-0.0.0.aar", reasons)

    def test_a_swiftpm_package_is_stale_once_the_staged_manifest_changes(self) -> None:
        source = Path(tempfile.mkdtemp())
        write_swift_package(source, "BlengFfi")
        packed = package_dist.package_swiftpm(source, self.dist, version="0.0.0")
        self.assertEqual(package_dist.stale_package(packed.manifest.parent)[0], "fresh")

        manifest_file = source / "Package.swift"
        manifest_file.write_text(
            manifest_file.read_text(encoding="utf-8") + "// edited\n", "utf-8"
        )
        verdict, reasons = package_dist.stale_package(packed.manifest.parent)
        self.assertEqual(verdict, "stale")
        self.assertIn("changed:swiftpm/BlengFfi/Package.swift", reasons)

    def test_a_gone_input_is_unverifiable_not_stale(self) -> None:
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        packed = package_dist.package_maven([repo], self.dist)
        shutil.rmtree(repo)

        verdict, reasons = package_dist.stale_package(packed.manifest.parent)
        self.assertEqual(verdict, "unverifiable")
        self.assertTrue(reasons)
        self.assertTrue(reasons[0].startswith("input-gone:"))


class StaleCommandTests(unittest.TestCase):
    def invoke(self, *arguments: str) -> tuple[int, str]:
        output = io.StringIO()
        with (
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            return package_dist.main(["stale", *arguments]), output.getvalue()

    def test_an_empty_dist_has_nothing_to_call_stale(self) -> None:
        code, output = self.invoke(str(Path(tempfile.mkdtemp())))
        self.assertEqual(code, 0)
        self.assertIn("dist_packages=0", output)

    def test_unverifiable_inputs_only_fail_in_strict_mode(self) -> None:
        dist = Path(tempfile.mkdtemp())
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        package_dist.package_maven([repo], dist)
        shutil.rmtree(repo)

        code, output = self.invoke(str(dist))
        self.assertEqual(code, 0)
        self.assertIn("unverifiable=1", output)

        code, _ = self.invoke(str(dist), "--strict")
        self.assertEqual(code, 1)

    def test_a_release_that_no_longer_matches_fails_even_when_packages_are_fresh(
        self,
    ) -> None:
        dist = Path(tempfile.mkdtemp())
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        package_dist.package_maven([repo], dist)
        package_dist.build_release(dist)

        code, output = self.invoke(str(dist))
        self.assertEqual(code, 0)
        self.assertIn("release=fresh", output)
        self.assertIn("fresh=1", output)

        (dist / "release/0.0.0/RELEASE.md").write_text("edited\n", "utf-8")
        code, output = self.invoke(str(dist))
        self.assertEqual(code, 1)
        self.assertIn("release=stale", output)
        self.assertIn("fresh=1 stale=0", output)

    def test_an_absent_release_is_not_a_failure(self) -> None:
        dist = Path(tempfile.mkdtemp())
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        package_dist.package_maven([repo], dist)

        code, output = self.invoke(str(dist))
        self.assertEqual(code, 0)
        self.assertIn("release=absent", output)

    def test_verify_covers_the_export_and_names_its_assets(self) -> None:
        dist = Path(tempfile.mkdtemp())
        repo = Path(tempfile.mkdtemp())
        write_maven_repo(repo, [("dev.blengine", "bleng", "0.0.0")])
        package_dist.package_maven([repo], dist)
        release = package_dist.build_release(dist)

        code, output = self.invoke_verify(str(dist))
        self.assertEqual(code, 0)
        self.assertIn("release_assets=1", output)

        (release / "bleng-android-maven-0.0.0.tar.gz").write_bytes(b"changed")
        code, output = self.invoke_verify(str(dist))
        self.assertEqual(code, 1)
        self.assertIn("dist_release=failed", output)

    def invoke_verify(self, *arguments: str) -> tuple[int, str]:
        output = io.StringIO()
        with (
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(output),
        ):
            return package_dist.main(["verify", *arguments]), output.getvalue()


class PubPackageTests(unittest.TestCase):
    def test_flutter_plugin_packs_deterministically_and_verifies_in_release(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            dist = Path(scratch) / "dist"
            source = package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng"
            packed = package_dist.package_pub(source, dist)
            self.assertEqual(packed.name, "flutter_bleng")
            self.assertEqual(packed.kind, "pub")
            self.assertTrue(packed.tarball is not None and packed.tarball.is_file())
            with tarfile.open(packed.tarball) as archive:
                members = archive.getnames()
            self.assertFalse(
                any("BlengFfiNative.xcframework" in member for member in members),
                "staged local XCFramework must never enter pub archive",
            )
            self.assertFalse(
                any(member.endswith(".podspec") for member in members),
                "no CocoaPods podspec should ship in pub archive",
            )

            manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
            package_dist.verify_pub(packed.manifest.parent, manifest)
            verdict, reasons = package_dist.stale_package(packed.manifest.parent)
            self.assertEqual((verdict, reasons), ("fresh", []))

            original = packed.tarball.read_bytes()
            apple = write_release_apple(Path(scratch) / "apple")
            package_dist.package_swiftpm(apple, dist, version=packed.version)
            release = package_dist.build_release(dist)
            self.assertTrue((release / packed.tarball.name).is_file())
            self.assertEqual(package_dist.verify_release(dist)["assets"], 2)
            published = release / packed.tarball.name
            native = release / f"BlengFfiNative-{packed.version}.xcframework.zip"
            url = (
                "https://github.com/VIDLG/blengine/releases/download/"
                f"v{packed.version}/{native.name}"
            )
            for platform in ("ios", "macos"):
                root = f"flutter_bleng/{platform}/flutter_bleng"
                member = f"{root}/Package.swift"
                path = 'path: "apple/BlengFfiNative.xcframework"'
                self.assertIn(path, read_tar_text(packed.tarball, member))
                rendered = read_tar_text(published, member)
                self.assertIn(f'url: "{url}"', rendered)
                self.assertIn(f'checksum: "{package_dist.sha256(native)}"', rendered)
                self.assertNotIn(path, rendered)
                anchor = f"{root}/Sources/CBlengFfiAnchor/bleng_ffi_anchor.c"
                self.assertEqual(
                    read_tar_text(published, anchor),
                    (source / anchor.removeprefix("flutter_bleng/")).read_text("utf-8"),
                )
            self.assertEqual(packed.tarball.read_bytes(), original)

            first = {p.name: p.read_bytes() for p in release.iterdir()}
            rebuilt = package_dist.build_release(dist)
            self.assertEqual(first, {p.name: p.read_bytes() for p in rebuilt.iterdir()})
            self.assertEqual(packed.tarball.read_bytes(), original)

    def test_flutter_release_requires_exactly_one_native_zip(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            dist = Path(scratch) / "dist"
            source = package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng"
            packed = package_dist.package_pub(source, dist)
            with self.assertRaises(package_dist.PackageError):
                package_dist.build_release(dist)
            apple = write_release_apple(Path(scratch) / "apple")
            for name in ("bleng-apple", "second-apple"):
                package_dist.package_swiftpm(
                    apple, dist, name=name, version=packed.version
                )
            with self.assertRaises(package_dist.PackageError):
                package_dist.build_release(dist)

    def test_dist_and_maven_reject_symlinks_traversal_and_stale_release_errors(
        self,
    ) -> None:
        from tools.packaging import android_audit, fingerprint

        self.assertIn(
            "tools/packaging/release_assets.py",
            fingerprint.PROFILE_INPUTS["apple-bleng"],
        )

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            dist = root / "dist"
            # 1. check_tree, _deterministic_tarball, _deterministic_zip, and _copy_pub_entry refuse symlinks.
            tree = root / "payload"
            tree.mkdir()
            (tree / "good.txt").write_text("ok\n", encoding="utf-8")
            (tree / "broken").symlink_to(root / "nonexistent")
            self.assertTrue(
                any("symlink shipped" in v for v in package_dist.check_tree(tree))
            )
            with self.assertRaisesRegex(package_dist.PackageError, "symlink"):
                package_dist._deterministic_tarball(tree, root / "out.tar.gz")
            file_link_tree = root / "zip-payload"
            file_link_tree.mkdir()
            secret = root / "secret.txt"
            secret.write_text("secret\n", encoding="utf-8")
            (file_link_tree / "leak.txt").symlink_to(secret)
            with self.assertRaisesRegex(package_dist.PackageError, "symlink"):
                package_dist._deterministic_zip(file_link_tree, root / "out.zip")
            with self.assertRaisesRegex(package_dist.PackageError, "symlink"):
                package_dist._copy_pub_entry(
                    file_link_tree / "leak.txt", root / "dst" / "leak.txt"
                )
            with self.assertRaisesRegex(package_dist.PackageError, "escapes"):
                package_dist._safe_child(root, ".", "manifest")

            # 2. verify_npm / verify_pub refuse traversal & symlinks (including manifest["name"]).
            pkg_dir = root / "npm-pkg"
            pkg_dir.mkdir()
            outside = root / "outside.tgz"
            outside.write_bytes(b"outside")
            (pkg_dir / "link.tgz").symlink_to(outside)
            for bad_tarball in ("../outside.tgz", str(outside), "link.tgz", "."):
                with self.assertRaises(package_dist.PackageError):
                    package_dist.verify_npm(pkg_dir, {"tarball": bad_tarball})
                with self.assertRaises(package_dist.PackageError):
                    package_dist.verify_pub(pkg_dir, {"tarball": bad_tarball})
            valid_pub_tgz = pkg_dir / "valid.tar.gz"
            write_tarball(
                valid_pub_tgz,
                {"flutter_bleng/pubspec.yaml": "name: flutter_bleng\nversion: 1.0.0\n"},
            )
            with self.assertRaisesRegex(package_dist.PackageError, "escapes"):
                package_dist.verify_pub(
                    pkg_dir,
                    {
                        "name": "../outside",
                        "version": "1.0.0",
                        "tarball": valid_pub_tgz.name,
                        "sha256": package_dist.sha256(valid_pub_tgz),
                        "bytes": valid_pub_tgz.stat().st_size,
                    },
                )

            # 3. verify_maven rejects traversal in coordinate segments and android_audit rejects symlinks.
            maven_dir = root / "maven-pkg"
            repo = maven_dir / "repo"
            repo.mkdir(parents=True)
            with self.assertRaises(package_dist.PackageError):
                package_dist.verify_maven(
                    maven_dir,
                    {
                        "payload": "repo",
                        "group": "dev.blengine",
                        "coordinates": [
                            {
                                "group": "dev.blengine",
                                "artifact": "../..",
                                "version": "1.0.0",
                                "files": [],
                            }
                        ],
                    },
                )
            (repo / "sneaky-link").symlink_to(root / "nonexistent")
            with self.assertRaisesRegex(RuntimeError, "symlink"):
                android_audit.audit_maven(repo, version="1.0.0")

            # 3b. package_swiftpm refuses a symlinked root before mutating existing dist.
            real_apple = write_release_apple(root / "real-apple")
            packed_apple = package_dist.package_swiftpm(
                real_apple, dist, version="1.2.3"
            )
            symlink_apple = root / "apple-symlink"
            symlink_apple.symlink_to(real_apple)
            with self.assertRaisesRegex(
                package_dist.PackageError, "refusing symlinked SwiftPM root"
            ):
                package_dist.package_swiftpm(symlink_apple, dist, version="1.2.3")
            self.assertTrue(packed_apple.manifest.is_file())
            shutil.rmtree(dist / "bleng-apple")

            # 4. stale_release reports cannot-export instead of crashing with uncaught PackageError.
            source = package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng"
            packed = package_dist.package_pub(source, dist)
            apple = write_release_apple(root / "apple")
            package_dist.package_swiftpm(apple, dist, version=packed.version)
            package_dist.build_release(dist)
            shutil.rmtree(dist / "bleng-apple")
            status, details = package_dist.stale_release(dist)
            self.assertEqual(status, "stale")
            self.assertTrue(
                any(item.startswith("cannot-export:") for item in details), details
            )

    def test_tar_shadowing_hardlinks_symlinks_and_zip_slip_fail_closed(self) -> None:
        import io
        import stat
        import tarfile
        import zipfile

        from tools.packaging import android_audit

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            # 1. verify_npm refuses shadowed ./package/ entries, hardlinks, out-of-root paths,
            #    and absolute main/files entry points.
            def _make_npm_tar(
                path: Path, entries: list[tuple[str, bytes | None, str | None]]
            ) -> dict:
                with tarfile.open(path, "w:gz") as tf:
                    for name, payload, linktarget in entries:
                        info = tarfile.TarInfo(name)
                        if linktarget is not None:
                            info.type = tarfile.LNKTYPE
                            info.linkname = linktarget
                            tf.addfile(info)
                        else:
                            assert payload is not None
                            info.size = len(payload)
                            tf.addfile(info, io.BytesIO(payload))
                return {
                    "kind": "npm",
                    "name": "@blengine/test",
                    "version": "1.0.0",
                    "tarball": path.name,
                    "sha256": package_dist.sha256(path),
                    "bytes": path.stat().st_size,
                }

            pkg_json = json.dumps(
                {"name": "@blengine/test", "version": "1.0.0", "main": "index.js"}
            ).encode()

            shadow_tgz = root / "shadow.tgz"
            shadow_manifest = _make_npm_tar(
                shadow_tgz,
                [
                    ("package/package.json", pkg_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                    ("package/index.js", b"good\n", None),
                    ("./package/index.js", b"evil\n", None),
                ],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid tarball path"
            ):
                package_dist.verify_npm(root, shadow_manifest)

            hardlink_tgz = root / "hardlink.tgz"
            hardlink_manifest = _make_npm_tar(
                hardlink_tgz,
                [
                    ("package/package.json", pkg_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                    ("package/index.js", b"good\n", None),
                    ("package/h.txt", None, "package/LICENSE"),
                ],
            )
            with self.assertRaisesRegex(package_dist.PackageError, "link entry"):
                package_dist.verify_npm(root, hardlink_manifest)

            outside_tgz = root / "outside.tgz"
            outside_manifest = _make_npm_tar(
                outside_tgz,
                [
                    ("package/package.json", pkg_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                    ("package/index.js", b"good\n", None),
                    ("stray/file.txt", b"x", None),
                ],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid tarball path"
            ):
                package_dist.verify_npm(root, outside_manifest)

            abs_main_json = json.dumps(
                {"name": "@blengine/test", "version": "1.0.0", "main": "/etc/hosts"}
            ).encode()
            abs_tgz = root / "abs.tgz"
            abs_manifest = _make_npm_tar(
                abs_tgz,
                [
                    ("package/package.json", abs_main_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                ],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "escapes package directory"
            ):
                package_dist.verify_npm(root, abs_manifest)

            # 2. verify_release and verify_package refuse symlinked release metadata and dirs.
            dist = root / "dist"
            source = package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng"
            packed = package_dist.package_pub(source, dist)
            apple = write_release_apple(root / "apple")
            package_dist.package_swiftpm(apple, dist, version=packed.version)
            release = package_dist.build_release(dist)
            package_dist.verify_release(dist)

            for meta_name in ("RELEASE.md", "SHA256SUMS", "release.json"):
                meta_path = release / meta_name
                outside_copy = root / f"outside-{meta_name}"
                outside_copy.write_bytes(meta_path.read_bytes())
                meta_path.unlink()
                meta_path.symlink_to(outside_copy)
                with self.assertRaisesRegex(package_dist.PackageError, "missing"):
                    package_dist.verify_release(dist)
                meta_path.unlink()
                meta_path.write_bytes(outside_copy.read_bytes())

            # Symlinked package manifest.json is refused by verify_package.
            pkg_manifest = packed.manifest
            outside_pkg_manifest = root / "outside-manifest.json"
            outside_pkg_manifest.write_bytes(pkg_manifest.read_bytes())
            pkg_manifest.unlink()
            pkg_manifest.symlink_to(outside_pkg_manifest)
            with self.assertRaisesRegex(package_dist.PackageError, "no manifest.json"):
                package_dist.verify_package(packed.manifest.parent)

            # 3. android_audit rejects ZIP symlink entries and zip-slip directory entries.
            buf_symlink = io.BytesIO()
            with zipfile.ZipFile(buf_symlink, "w") as zf:
                info = zipfile.ZipInfo("AndroidManifest.xml")
                info.external_attr = (stat.S_IFLNK | 0o777) << 16
                zf.writestr(info, b"<manifest/>")
            with (
                zipfile.ZipFile(io.BytesIO(buf_symlink.getvalue())) as zf,
                self.assertRaisesRegex(RuntimeError, "symlink entry"),
            ):
                android_audit.validate_aar_payload(zf)

            buf_dirslip = io.BytesIO()
            with zipfile.ZipFile(buf_dirslip, "w") as zf:
                zf.writestr("../../escaped/", b"")
            with (
                zipfile.ZipFile(io.BytesIO(buf_dirslip.getvalue())) as zf,
                self.assertRaisesRegex(RuntimeError, "invalid zip entry path"),
            ):
                android_audit.validate_aar_payload(zf)

            buf_classes = io.BytesIO()
            with zipfile.ZipFile(buf_classes, "w") as zf:
                zf.writestr("../../escaped/", b"")
            with self.assertRaisesRegex(RuntimeError, "invalid zip entry path"):
                android_audit.validate_classes(buf_classes.getvalue())

            # 4. File-vs-dir collisions, non-empty dirs, trailing-slash regular files,
            #    empty Maven coordinates, missing package.json, and SwiftPM injection fail closed.
            buf_nonempty_dir = io.BytesIO()
            with zipfile.ZipFile(buf_nonempty_dir, "w") as zf:
                zf.writestr("AndroidManifest.xml/", b"HIDDEN_BYTES")
            with (
                zipfile.ZipFile(io.BytesIO(buf_nonempty_dir.getvalue())) as zf,
                self.assertRaisesRegex(RuntimeError, "non-empty directory"),
            ):
                android_audit.validate_aar_payload(zf)

            buf_collision = io.BytesIO()
            with zipfile.ZipFile(buf_collision, "w") as zf:
                zf.writestr("AndroidManifest.xml", b"<manifest/>")
                zf.writestr("AndroidManifest.xml/", b"")
            with (
                zipfile.ZipFile(io.BytesIO(buf_collision.getvalue())) as zf,
                self.assertRaisesRegex(RuntimeError, "colliding zip entry"),
            ):
                android_audit.validate_aar_payload(zf)

            trailing_file_tgz = root / "trailing-file.tgz"
            trailing_manifest = _make_npm_tar(
                trailing_file_tgz,
                [
                    ("package/package.json", pkg_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                    ("package/index.js/", b"good\n", None),
                ],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid tarball path"
            ):
                package_dist.verify_npm(root, trailing_manifest)

            ancestor_tgz = root / "ancestor.tgz"
            ancestor_manifest = _make_npm_tar(
                ancestor_tgz,
                [
                    ("package/package.json", pkg_json, None),
                    ("package/LICENSE", b"MIT\n", None),
                    ("package/a", b"file\n", None),
                    ("package/a/b", b"nested\n", None),
                ],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "file/directory collision"
            ):
                package_dist.verify_npm(root, ancestor_manifest)

            no_pkg_tgz = root / "no-pkg.tgz"
            no_pkg_manifest = _make_npm_tar(
                no_pkg_tgz,
                [("package/LICENSE", b"MIT\n", None)],
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "missing package/package.json"
            ):
                package_dist.verify_npm(root, no_pkg_manifest)

            empty_maven = root / "empty-maven"
            (empty_maven / "repo").mkdir(parents=True)
            with self.assertRaisesRegex(
                package_dist.PackageError, "lists no coordinates"
            ):
                package_dist.verify_maven(
                    empty_maven,
                    {
                        "kind": "maven",
                        "name": "bleng-android",
                        "group": "dev.blengine",
                        "version": "1.0.0",
                        "payload": "repo",
                        "coordinates": [],
                    },
                )

            sample_swift = (
                ".binaryTarget(\n"
                '    name: "BlengFfiNative",\n'
                '    path: "apple/BlengFfiNative.xcframework"\n'
                ")"
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid SwiftPM binaryTarget checksum"
            ):
                package_dist.render_release_swiftpm_manifest(
                    sample_swift,
                    binary_target="BlengFfiNative",
                    url="https://example.com/a.zip",
                    checksum="not-hex",
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid SwiftPM binaryTarget url"
            ):
                package_dist.render_release_swiftpm_manifest(
                    sample_swift,
                    binary_target="BlengFfiNative",
                    url='https://example.com/a.zip",\n//injected',
                    checksum="a" * 64,
                )

            # 5. ZIP NUL-truncated orig_filename, PAX tar NUL byte, Maven release wrong
            #    version / stray files / non-string coordinates, and pub excluded files/dirs.
            buf_nul_zip = io.BytesIO()
            with zipfile.ZipFile(buf_nul_zip, "w") as zf:
                zf.writestr("AndroidManifest.xmlXevil", b"<manifest/>")
            nul_aar_bytes = buf_nul_zip.getvalue().replace(
                b"AndroidManifest.xmlXevil", b"AndroidManifest.xml\x00evil"
            )
            with (
                zipfile.ZipFile(io.BytesIO(nul_aar_bytes)) as zf,
                self.assertRaisesRegex(RuntimeError, "NUL-truncated zip entry"),
            ):
                android_audit.validate_aar_payload(zf)

            nul_xc = root / "BlengFfiNative-1.0.0.xcframework.zip"
            buf_nul_xc = io.BytesIO()
            with zipfile.ZipFile(buf_nul_xc, "w") as zf:
                zf.writestr("BlengFfiNative.xcframework/Info.plistXevil", b"<plist/>")
            nul_xc.write_bytes(
                buf_nul_xc.getvalue().replace(b"Info.plistXevil", b"Info.plist\x00evil")
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "NUL-truncated XCFramework ZIP path"
            ):
                package_dist._verify_apple_zip(nul_xc)

            pax_nul_tar = root / "pax-nul.tgz"
            with tarfile.open(pax_nul_tar, "w:gz", format=tarfile.PAX_FORMAT) as tf:
                info = tarfile.TarInfo("package/index.js")
                info.pax_headers = {"path": "package/index.js\x00evil"}
                info.size = 4
                tf.addfile(info, io.BytesIO(b"good"))
            with (
                tarfile.open(pax_nul_tar) as tf,
                self.assertRaisesRegex(
                    package_dist.PackageError, "invalid tarball path"
                ),
            ):
                package_dist._validate_tar_members(
                    tf, root_name="package", label=pax_nul_tar.name
                )

            # Pub excluded dirs (apple/) and files (local.properties) rejected by verify_pub
            # and _verify_mobile_archive.
            pub_dist = root / "pub-dist"
            packed_pub = package_dist.package_pub(
                package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng", pub_dist
            )
            pub_manifest = json.loads(packed_pub.manifest.read_text(encoding="utf-8"))
            for bad_member, expected_err in [
                (
                    "flutter_bleng/ios/flutter_bleng/apple/stale.txt",
                    "excluded pub directory",
                ),
                ("flutter_bleng/android/local.properties", "excluded pub file"),
            ]:
                bad_pub = root / f"bad-pub-{Path(bad_member).name}.tar.gz"
                with (
                    tarfile.open(packed_pub.tarball, "r:gz") as src_tf,
                    tarfile.open(bad_pub, "w:gz") as dst_tf,
                ):
                    for member in src_tf.getmembers():
                        payload = src_tf.extractfile(member)
                        dst_tf.addfile(member, payload)
                    extra = tarfile.TarInfo(bad_member)
                    extra.size = 3
                    dst_tf.addfile(extra, io.BytesIO(b"bad"))
                bad_manifest = dict(
                    pub_manifest,
                    tarball=bad_pub.name,
                    sha256=package_dist.sha256(bad_pub),
                    bytes=bad_pub.stat().st_size,
                )
                with self.assertRaisesRegex(package_dist.PackageError, expected_err):
                    package_dist.verify_pub(root, bad_manifest)
                with self.assertRaisesRegex(
                    package_dist.PackageError,
                    "local staging path|excluded pub file",
                ):
                    package_dist._verify_mobile_archive(
                        bad_pub,
                        "flutter_bleng",
                        package_dist.MOBILE_SWIFT_MANIFESTS["flutter_bleng"],
                        "https://example.com/a.zip",
                        "a" * 64,
                    )

            # Maven release archive (complete=False): wrong version, stray file, non-string coord.
            bad_mvn_ver = root / "bad-maven-ver.tar.gz"
            with tarfile.open(bad_mvn_ver, "w:gz") as tf:
                pom_bytes = b"<project/>"
                info = tarfile.TarInfo("repo/dev/blengine/bleng/9.9.9/bleng-9.9.9.pom")
                info.size = len(pom_bytes)
                tf.addfile(info, io.BytesIO(pom_bytes))
            with self.assertRaisesRegex(
                package_dist.PackageError, "Maven coordinate versions"
            ):
                package_dist._verify_maven_release_archive(
                    bad_mvn_ver,
                    {
                        "extract_to": "repo",
                        "coordinates": ["dev.blengine:bleng:9.9.9"],
                    },
                    version="1.0.0",
                    complete=False,
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid Maven coordinates"
            ):
                package_dist._verify_maven_release_archive(
                    bad_mvn_ver,
                    {"extract_to": "repo", "coordinates": [123]},
                    version="1.0.0",
                    complete=False,
                )

            bad_mvn_stray = root / "bad-maven-stray.tar.gz"
            with tarfile.open(bad_mvn_stray, "w:gz") as tf:
                for name, data in [
                    ("repo/dev/blengine/bleng/1.0.0/bleng-1.0.0.pom", b"<project/>"),
                    ("repo/evil.jar", b"payload"),
                ]:
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    tf.addfile(info, io.BytesIO(data))
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected file in Maven tarball"
            ):
                package_dist._verify_maven_release_archive(
                    bad_mvn_stray,
                    {
                        "extract_to": "repo",
                        "coordinates": ["dev.blengine:bleng:1.0.0"],
                    },
                    version="1.0.0",
                    complete=False,
                )

            # 6. Round 4 hardening: multi-segment pub name bypass, dotted Maven group collision,
            #    corrupt DEFLATE / truncated gzip streams, forged file_size==0 ZIP dir payloads,
            #    _safe_child NUL byte, malformed manifests, and release schema:true.
            with self.assertRaisesRegex(package_dist.PackageError, "invalid"):
                package_dist._safe_child(root, "foo\x00bar", "test")

            multi_pub_manifest = dict(pub_manifest, name="foo/foo")
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid pub package name"
            ):
                package_dist.verify_pub(packed_pub.manifest.parent, multi_pub_manifest)

            dotted_mvn = root / "dotted-maven.tar.gz"
            with tarfile.open(dotted_mvn, "w:gz") as tf:
                for name, data in [
                    ("repo/dev.blengine/bleng/1.0.0/bleng-1.0.0.pom", b"<project/>"),
                ]:
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    tf.addfile(info, io.BytesIO(data))
            with self.assertRaisesRegex(
                package_dist.PackageError, "not dotted segment"
            ):
                package_dist._verify_maven_release_archive(
                    dotted_mvn,
                    {
                        "extract_to": "repo",
                        "coordinates": ["dev.blengine:bleng:1.0.0"],
                    },
                    version="1.0.0",
                    complete=False,
                )

            # Forged file_size == 0 ZIP directory entry with hidden compressed payload.
            buf_forged = io.BytesIO()
            with zipfile.ZipFile(
                buf_forged, "w", compression=zipfile.ZIP_DEFLATED
            ) as zf:
                zf.writestr("jni/", b"HIDDEN" * 40)
            raw_forged = bytearray(buf_forged.getvalue())
            orig_size_le = (len(b"HIDDEN" * 40)).to_bytes(4, "little")
            zero_le = (0).to_bytes(4, "little")
            raw_forged = raw_forged.replace(orig_size_le, zero_le)
            with (
                zipfile.ZipFile(io.BytesIO(bytes(raw_forged))) as zf,
                self.assertRaisesRegex(
                    RuntimeError, "non-empty directory|corrupt directory"
                ),
            ):
                android_audit.validate_aar_payload(zf)

            # Corrupt DEFLATE payload in XCFramework ZIP -> PackageError (not raw zlib.error).
            corrupt_xc = root / "BlengFfiNative-1.0.0.xcframework.zip"
            buf_xc = io.BytesIO()
            with zipfile.ZipFile(buf_xc, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                zf.writestr(
                    "BlengFfiNative.xcframework/Info.plist",
                    b"<plist>" + b"A" * 200 + b"</plist>",
                )
            xc_bytes = bytearray(buf_xc.getvalue())
            # Flip a byte inside the compressed stream right after local header + filename.
            header_end = 30 + len("BlengFfiNative.xcframework/Info.plist")
            xc_bytes[header_end] ^= 0xFF
            corrupt_xc.write_bytes(bytes(xc_bytes))
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid XCFramework ZIP"
            ):
                package_dist._verify_apple_zip(corrupt_xc)

            # Truncated .tar.gz -> PackageError (not raw EOFError).
            raw_pub = packed_pub.tarball.read_bytes()
            trunc_tgz = root / "trunc.tgz"
            trunc_tgz.write_bytes(raw_pub[: len(raw_pub) // 2])
            trunc_manifest = dict(
                pub_manifest,
                tarball=trunc_tgz.name,
                sha256=package_dist.sha256(trunc_tgz),
                bytes=trunc_tgz.stat().st_size,
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "cannot extract pub tarball"
            ):
                package_dist.verify_pub(root, trunc_manifest)

            # Malformed manifest.json (non-dict) and npm None==None bypass rejected as PackageError.
            bad_pkg_dir = root / "bad-pkg"
            bad_pkg_dir.mkdir()
            (bad_pkg_dir / "manifest.json").write_text("[]", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "must be a JSON object"
            ):
                package_dist.verify_package(bad_pkg_dir)

            with self.assertRaisesRegex(
                package_dist.PackageError, "malformed npm manifest"
            ):
                package_dist.verify_npm(
                    root,
                    {
                        "name": None,
                        "version": "1.0.0",
                        "tarball": "x.tgz",
                        "sha256": "a" * 64,
                        "bytes": 1,
                    },
                )

            # 7. Round 5 hardening: unknown XML encoding LookupError, corrupt ZIP_BZIP2,
            #    overlong _safe_child segment, and release_smoke._package_json missing member.
            unknown_enc_xml = b'<?xml version="1.0" encoding="no-such-enc"?><manifest/>'
            with self.assertRaisesRegex(RuntimeError, "invalid AAR manifest"):
                android_audit.validate_manifest(unknown_enc_xml)

            enc_xc = root / "BlengFfiNative-1.0.0-enc.xcframework.zip"
            with zipfile.ZipFile(enc_xc, "w") as zf:
                zf.writestr("BlengFfiNative.xcframework/Info.plist", unknown_enc_xml)
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid XCFramework ZIP"
            ):
                package_dist._verify_apple_zip(enc_xc)

            buf_bz2 = io.BytesIO()
            with zipfile.ZipFile(buf_bz2, "w", compression=zipfile.ZIP_BZIP2) as zf:
                zf.writestr("jni/", b"")
            bz2_bad = io.BytesIO()
            with zipfile.ZipFile(bz2_bad, "w", compression=zipfile.ZIP_BZIP2) as zf:
                zf.writestr(
                    "AndroidManifest.xml", b"<manifest>" + b"B" * 200 + b"</manifest>"
                )
            bz2_raw = bytearray(bz2_bad.getvalue())
            bz2_raw[30 + len("AndroidManifest.xml") + 4] ^= 0xFF
            with (
                zipfile.ZipFile(io.BytesIO(bytes(bz2_raw))) as zf,
                self.assertRaisesRegex(RuntimeError, "AAR|corrupt"),
            ):
                android_audit.validate_aar_payload(zf)

            with self.assertRaisesRegex(package_dist.PackageError, "invalid"):
                package_dist._safe_child(root, "a" * 300, "long")

            from tools.packaging import release_smoke

            with (
                tarfile.open(no_pkg_tgz) as tf,
                self.assertRaisesRegex(
                    package_dist.PackageError, "invalid package.json"
                ),
            ):
                release_smoke._package_json(tf)

            # 8. Round 6 hardening: multi-byte XML encoding ValueError, overlong Maven file/POM,
            #    missing Maven/SwiftPM version, missing Maven payload in partial build_release,
            #    and truncated tarball inside release_smoke._package_json.
            utf7_xml = b'<?xml version="1.0" encoding="utf-7"?><manifest/>'
            with self.assertRaisesRegex(RuntimeError, "invalid AAR manifest"):
                android_audit.validate_manifest(utf7_xml)
            bad_meta_xml = root / "maven-metadata.xml"
            bad_meta_xml.write_bytes(
                b'<?xml version="1.0" encoding="utf-7"?><metadata/>'
            )
            with self.assertRaisesRegex(RuntimeError, "invalid Maven metadata XML"):
                android_audit.validate_maven_metadata(
                    bad_meta_xml,
                    group="dev.blengine",
                    artifact="bleng",
                    version="1.0.0",
                )

            long_mvn_dir = root / "long-mvn"
            (long_mvn_dir / "repo/dev/blengine/bleng/1.0.0").mkdir(parents=True)
            with self.assertRaisesRegex(package_dist.PackageError, "invalid"):
                package_dist.verify_maven(
                    long_mvn_dir,
                    {
                        "kind": "maven",
                        "name": "bleng-android",
                        "group": "dev.blengine",
                        "version": "1.0.0",
                        "payload": "repo",
                        "coordinates": [
                            {
                                "group": "dev.blengine",
                                "artifact": "bleng",
                                "version": "1.0.0",
                                "files": [
                                    {"path": "a" * 300, "sha256": "0" * 64, "bytes": 0}
                                ],
                            }
                        ],
                    },
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "missing package version"
            ):
                package_dist.verify_maven(
                    long_mvn_dir,
                    {
                        "kind": "maven",
                        "name": "bleng-android",
                        "payload": "repo",
                        "coordinates": [],
                    },
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "missing package version"
            ):
                package_dist.verify_swiftpm(
                    long_mvn_dir,
                    {
                        "kind": "swiftpm",
                        "name": "bleng-apple",
                        "payload": "repo",
                    },
                )

            missing_mvn_dist = root / "missing-mvn-dist"
            mvn_pkg_dir = missing_mvn_dist / "bleng-android" / "1.0.0"
            mvn_pkg_dir.mkdir(parents=True)
            (mvn_pkg_dir / "manifest.json").write_text(
                json.dumps(
                    {
                        "kind": "maven",
                        "name": "bleng-android",
                        "version": "1.0.0",
                        "payload": "nonexistent_repo",
                        "coordinates": [],
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "missing Maven payload directory"
            ):
                package_dist.build_release(missing_mvn_dist, complete=False)

            # 9. Round 7 hardening: traversal/dot version in _single_version / build_release /
            #    stale_release must never wipe dist/, multi-segment Maven payload rejected,
            #    and stale_package / _report_staleness handle malformed manifest.json cleanly.
            for bad_version in (".", "..", "../escape", "/tmp/pwn", "1.0.0\x00x"):
                bad_ver_dist = root / f"bad-ver-{abs(hash(bad_version))}"
                pkg_dir = bad_ver_dist / "@blengine" / "tauri-bleng" / "1.0.0"
                pkg_dir.mkdir(parents=True)
                (pkg_dir / "pkg.tgz").write_bytes(b"placeholder")
                (pkg_dir / "manifest.json").write_text(
                    json.dumps(
                        {
                            "kind": "npm",
                            "name": "@blengine/tauri-bleng",
                            "version": bad_version,
                            "tarball": "pkg.tgz",
                            "sha256": "0" * 64,
                            "bytes": 11,
                        }
                    ),
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(
                    package_dist.PackageError, "invalid package version"
                ):
                    package_dist.build_release(bad_ver_dist, complete=False)
                # Ensure dist/ contents were NOT wiped!
                self.assertTrue((pkg_dir / "manifest.json").is_file())
                verdict, _ = package_dist.stale_release(bad_ver_dist)
                self.assertEqual(verdict, "stale")

            sub_mvn = root / "sub-mvn"
            (sub_mvn / "sub/repo/dev/blengine/bleng/1.0.0").mkdir(parents=True)
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid Maven payload"
            ):
                package_dist.verify_maven(
                    sub_mvn,
                    {
                        "kind": "maven",
                        "name": "bleng-android",
                        "group": "dev.blengine",
                        "version": "1.0.0",
                        "payload": "sub/repo",
                        "coordinates": [
                            {
                                "group": "dev.blengine",
                                "artifact": "bleng",
                                "version": "1.0.0",
                                "files": [],
                            }
                        ],
                    },
                )

            malformed_dist = root / "malformed-stale-dist"
            bad_stale_pkg = malformed_dist / "@blengine" / "tauri-bleng" / "1.0.0"
            bad_stale_pkg.mkdir(parents=True)
            (bad_stale_pkg / "manifest.json").write_text("[]", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "must be a JSON object"
            ):
                package_dist.stale_package(bad_stale_pkg)
            buf_out = io.StringIO()
            with contextlib.redirect_stdout(buf_out):
                rc = package_dist._report_staleness(malformed_dist)
            self.assertEqual(rc, 1)
            self.assertIn("dist_package=stale", buf_out.getvalue())

            # 10. Round 8 hardening: poisoned manifest["name"] in stale_package must never escape
            #     TemporaryDirectory or wipe victim dir; _print_listing handles malformed/symlink
            #     manifest; stale_package handles bad source/package.json; _prune_other_versions
            #     and stale_release handle symlinks cleanly.
            victim = root / "victim-dir"
            victim.mkdir()
            (victim / "keep.txt").write_text("precious", encoding="utf-8")
            staged_repo = root / "staged-mvn"
            write_maven_repo(staged_repo, [("dev.blengine", "bleng", "1.0.0")])
            poisoned_dist = root / "poisoned-dist"
            poisoned_pkg = poisoned_dist / "bleng-android" / "1.0.0"
            poisoned_pkg.mkdir(parents=True)
            (poisoned_pkg / "manifest.json").write_text(
                json.dumps(
                    {
                        "kind": "maven",
                        "name": str(victim),
                        "group": "dev.blengine",
                        "version": "1.0.0",
                        "payload": "repo",
                        "sources": [str(staged_repo)],
                        "coordinates": [],
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid package name"
            ):
                package_dist.stale_package(poisoned_pkg)
            self.assertTrue((victim / "keep.txt").is_file())

            # _print_listing / main(["list", ...]) rejects malformed manifest cleanly (rc=1).
            err_buf = io.StringIO()
            with contextlib.redirect_stderr(err_buf):
                list_rc = package_dist.main(["list", str(malformed_dist)])
            self.assertEqual(list_rc, 1)
            self.assertIn("dist_list=failed", err_buf.getvalue())

            # Overlong source path in stale_package raises PackageError (not raw OSError).
            long_src_pkg = root / "long-src-pkg"
            long_src_pkg.mkdir()
            (long_src_pkg / "manifest.json").write_text(
                json.dumps(
                    {
                        "kind": "npm",
                        "name": "@blengine/tauri-bleng",
                        "version": "1.0.0",
                        "source": "a" * 300,
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid recorded source path"
            ):
                package_dist.stale_package(long_src_pkg)

            # _prune_other_versions unlinks sibling symlinks instead of crashing shutil.rmtree.
            prune_root = root / "prune-root"
            keep_dir = prune_root / "1.0.0"
            keep_dir.mkdir(parents=True)
            (prune_root / "0.9.0").symlink_to(victim)
            (prune_root / "0.8.0").symlink_to(root / "nonexistent-target")
            package_dist._prune_other_versions(keep_dir, "1.0.0")
            self.assertFalse((prune_root / "0.9.0").is_symlink())
            self.assertFalse((prune_root / "0.8.0").is_symlink())
            self.assertTrue((victim / "keep.txt").is_file())

            # stale_release detects dangling symlink sibling as stale (not fresh).
            sym_dist = root / "sym-release-dist"
            package_dist.package_maven([staged_repo], sym_dist)
            rel_dir = package_dist.build_release(sym_dist)
            (rel_dir.parent / "0.9.0").symlink_to(root / "nonexistent-target")
            verdict, reasons = package_dist.stale_release(sym_dist)
            self.assertEqual(verdict, "stale")
            self.assertTrue(any("symlink-export" in r for r in reasons))

            # 11. Round 9 hardening: verify_npm rejects traversal name, reserved "release" name
            #     rejected, non-dir/dangling-symlink dist/release rejected, symlink manifest.json
            #     refused by package_pub, build_release version="previous" succeeds on rebuild,
            #     and stale_release detects stray manifest.json inside release dir.
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid package name"
            ):
                package_dist.verify_npm(
                    root,
                    {
                        "name": "../../evil",
                        "version": "1.0.0",
                        "tarball": "x.tgz",
                        "sha256": "a" * 64,
                        "bytes": 1,
                    },
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "reserved package name"
            ):
                package_dist.package_maven(
                    [staged_repo], root / "res-dist", name="release", version="1.0.0"
                )

            non_dir_rel_dist = root / "nondir-rel-dist"
            non_dir_rel_dist.mkdir()
            (non_dir_rel_dist / "release").write_text("not a dir", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "release root must be a directory"
            ):
                package_dist.verify_release(non_dir_rel_dist, complete=False)
            buf_err = io.StringIO()
            with contextlib.redirect_stderr(buf_err):
                self.assertEqual(
                    package_dist.main(
                        ["verify", "--allow-empty", str(non_dir_rel_dist)]
                    ),
                    1,
                )

            # build_release with version == "previous" rebuilds cleanly without colliding with scratch/previous.
            prev_repo = root / "prev-repo"
            write_maven_repo(prev_repo, [("dev.blengine", "bleng", "previous")])
            prev_dist = root / "prev-dist"
            package_dist.package_maven([prev_repo], prev_dist, version="previous")
            rel1 = package_dist.build_release(prev_dist)
            rel2 = package_dist.build_release(prev_dist)
            self.assertEqual(rel1, rel2)
            # Stray manifest.json inside release dir marks release stale.
            (rel2 / "manifest.json").write_text("{}", encoding="utf-8")
            v_stray, _ = package_dist.stale_release(prev_dist)
            self.assertEqual(v_stray, "stale")
            (rel2 / "manifest.json").unlink()

            # 12. Round 10 hardening: case-insensitive reserved "Release" rejected, empty
            #     dist/release/ without --allow-empty exits 1, stray regular file in dist/release/
            #     and stray empty subdir in dist/release/<v>/ fail closed, orphan release with 0
            #     packages reports stale, and symlink manifest.json is refused before mutation.
            with self.assertRaisesRegex(
                package_dist.PackageError, "reserved package name"
            ):
                package_dist.package_maven(
                    [staged_repo],
                    root / "cap-res-dist",
                    name="Release",
                    version="1.0.0",
                )
            with self.assertRaisesRegex(
                package_dist.PackageError, "reserved pub package name"
            ):
                package_dist.verify_pub(
                    packed_pub.manifest.parent,
                    dict(pub_manifest, name="release"),
                )

            empty_rel_dist = root / "empty-rel-dist"
            (empty_rel_dist / "release").mkdir(parents=True)
            err_empty = io.StringIO()
            with contextlib.redirect_stderr(err_empty):
                self.assertEqual(package_dist.main(["verify", str(empty_rel_dist)]), 1)

            (rel2.parent / "stray.txt").write_text("junk", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected non-directory entry"
            ):
                package_dist.verify_release(prev_dist)
            v_stray_file, _ = package_dist.stale_release(prev_dist)
            self.assertEqual(v_stray_file, "stale")
            (rel2.parent / "stray.txt").unlink()

            (rel2 / "empty_subdir").mkdir()
            v_stray_dir, _ = package_dist.stale_release(prev_dist)
            self.assertEqual(v_stray_dir, "stale")
            (rel2 / "empty_subdir").rmdir()

            orphan_dist = root / "orphan-rel-dist"
            (orphan_dist / "release" / "1.0.0").mkdir(parents=True)
            v_orphan, _ = package_dist.stale_release(orphan_dist)
            self.assertEqual(v_orphan, "stale")

            # Pre-existing symlink manifest.json refused BEFORE pruning prior version.
            sym_pub_dist = root / "sym-pub-dist"
            prior_ver = sym_pub_dist / "flutter_bleng" / "0.0.1"
            prior_ver.mkdir(parents=True)
            (prior_ver / "manifest.json").write_text("{}", encoding="utf-8")
            cur_ver = sym_pub_dist / "flutter_bleng" / packed_pub.version
            cur_ver.mkdir(parents=True)
            (cur_ver / "manifest.json").symlink_to(victim / "keep.txt")
            with self.assertRaisesRegex(
                package_dist.PackageError, "refusing symlink manifest"
            ):
                package_dist.package_pub(
                    package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng",
                    sym_pub_dist,
                )
            self.assertTrue((prior_ver / "manifest.json").is_file())

            # 13. Round 11 hardening: case-variant archive symlink refused without clobbering
            #     target; failed package_maven preserves prior dist/ version; symlinked package
            #     directory surfaced by dist_packages and rejected by main verify / stale.
            case_sym_dist = root / "case-sym-dist"
            case_ver = case_sym_dist / "flutter_bleng" / packed_pub.version
            case_ver.mkdir(parents=True)
            (case_ver / f"FLUTTER_BLENG-{packed_pub.version}.TAR.GZ").symlink_to(
                victim / "keep.txt"
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "refusing symlink in package destination"
            ):
                package_dist.package_pub(
                    package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng",
                    case_sym_dist,
                )
            self.assertEqual(
                (victim / "keep.txt").read_text(encoding="utf-8"), "precious"
            )

            # Failed package_maven preserves existing prior version intact.
            atomic_mvn_dist = root / "atomic-mvn-dist"
            prior_mvn_repo = root / "prior-mvn-repo"
            write_maven_repo(prior_mvn_repo, [("dev.blengine", "bleng", "0.9.0")])
            prior_packed = package_dist.package_maven([prior_mvn_repo], atomic_mvn_dist)
            bad_mvn_repo = root / "bad-mvn-repo"
            write_maven_repo(bad_mvn_repo, [("dev.blengine", "bleng", "1.0.0")])
            (bad_mvn_repo / "dev/blengine/bleng/1.0.0/sym.txt").symlink_to(
                victim / "keep.txt"
            )
            with self.assertRaisesRegex(package_dist.PackageError, "refusing symlink"):
                package_dist.package_maven([bad_mvn_repo], atomic_mvn_dist)
            self.assertTrue(prior_packed.manifest.is_file())

            # Symlinked package directory is caught by dist_packages + main verify + stale.
            sym_pkg_dist = root / "sym-pkg-dist"
            sym_pkg_dist.mkdir()
            (sym_pkg_dist / "bleng-android").mkdir()
            (sym_pkg_dist / "bleng-android" / "0.9.0").symlink_to(
                prior_packed.manifest.parent
            )
            err_sym = io.StringIO()
            with contextlib.redirect_stderr(err_sym):
                self.assertEqual(
                    package_dist.main(["verify", "--allow-empty", str(sym_pkg_dist)]),
                    1,
                )
            self.assertIn("must not be a symlink", err_sym.getvalue())
            out_stale = io.StringIO()
            with contextlib.redirect_stdout(out_stale):
                self.assertEqual(package_dist.main(["stale", str(sym_pkg_dist)]), 1)

            # 14. Round 12 hardening: symlinked/non-dir dist root fails closed across
            #     dist_packages/verify/stale/list/render_rn_spm_from_release, non-npm '@'
            #     names rejected, pub package named 'stage-pkg' packs cleanly, chmod 0555
            #     build_release/publish raises PackageError (not raw OSError), and
            #     framework_slices ignores '*.a' directories.
            sym_dist_root = root / "link-to-dist"
            sym_dist_root.symlink_to(prev_dist)
            file_dist_root = root / "file-as-dist"
            file_dist_root.write_text("not a dir", encoding="utf-8")
            for bad_dist in (sym_dist_root, file_dist_root):
                with self.assertRaisesRegex(package_dist.PackageError, "dist root"):
                    package_dist.dist_packages(bad_dist)
                with self.assertRaisesRegex(package_dist.PackageError, "dist root"):
                    package_dist.verify_release(bad_dist, complete=False)
                with self.assertRaisesRegex(package_dist.PackageError, "dist root"):
                    package_dist.render_rn_spm_from_release(
                        base_url="https://example.invalid/v1.0.0", dist=bad_dist
                    )
                v_bad_rel, _ = package_dist.stale_release(bad_dist)
                self.assertEqual(v_bad_rel, "stale")
                err_b = io.StringIO()
                with contextlib.redirect_stderr(err_b):
                    self.assertEqual(
                        package_dist.main(["verify", "--allow-empty", str(bad_dist)]), 1
                    )
                    self.assertEqual(package_dist.main(["list", str(bad_dist)]), 1)
                out_b = io.StringIO()
                with contextlib.redirect_stdout(out_b):
                    self.assertEqual(
                        package_dist.main(["stale", "--strict", str(bad_dist)]), 1
                    )

            for non_npm_kind in ("pub", "maven", "swiftpm"):
                with self.assertRaisesRegex(
                    package_dist.PackageError, "invalid package name"
                ):
                    package_dist._validate_package_name(
                        "@scoped-non-npm", kind=non_npm_kind
                    )

            stage_pkg_src = root / "stage-pkg-pub-src"
            stage_pkg_src.mkdir()
            (stage_pkg_src / "pubspec.yaml").write_text(
                "name: stage-pkg\nversion: 1.0.0\n", encoding="utf-8"
            )
            (stage_pkg_src / "LICENSE").write_text("MIT\n", encoding="utf-8")
            for req in package_dist.PUB_REQUIRED_FILES:
                req_path = stage_pkg_src / req
                req_path.parent.mkdir(parents=True, exist_ok=True)
                if not req_path.exists():
                    req_path.write_text("// stub\n", encoding="utf-8")
            stage_pkg_dist = root / "stage-pkg-dist"
            packed_stage_pkg = package_dist.package_pub(stage_pkg_src, stage_pkg_dist)
            self.assertEqual(packed_stage_pkg.name, "stage-pkg")
            self.assertTrue(packed_stage_pkg.manifest.is_file())

            # framework_slices ignores directories named '*.a'.
            dir_a_fw = root / "DirA.xcframework"
            (dir_a_fw / "ios-arm64" / "libbleng_ffi.a").mkdir(parents=True)
            self.assertEqual(package_dist.framework_slices(dir_a_fw), [])

            # Read-only dist / unreadable package dir raises PackageError (not raw PermissionError).
            if os.geteuid() != 0:
                ro_dist = root / "ro-release-dist"
                ro_packed = package_dist.package_maven([staged_repo], ro_dist)
                os.chmod(ro_dist, 0o555)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot build release"
                    ):
                        package_dist.build_release(ro_dist)
                finally:
                    os.chmod(ro_dist, 0o755)
                os.chmod(ro_packed.manifest.parent, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot publish"
                    ):
                        package_dist.package_maven([staged_repo], ro_dist)
                finally:
                    os.chmod(ro_packed.manifest.parent, 0o755)

            # 15. Round 13 hardening: explicit empty version="" rejected in Maven/SwiftPM,
            #     malformed CHANGELOG wrapped into PackageError, empty stray Maven payload dir
            #     rejected by verify_maven and stale_package, NUL byte in recorded source raises
            #     PackageError, and render_rn_spm_from_release rejects empty base_url and './' asset.
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid Maven package version"
            ):
                package_dist.package_maven(
                    [staged_repo], root / "empty-v-mvn", version=""
                )

            sw_src = root / "empty-v-swift-src"
            write_swift_package(sw_src)
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid SwiftPM package version"
            ):
                package_dist.package_swiftpm(sw_src, root / "empty-v-sw", version="")

            bad_cl_root = root / "bad-changelog"
            bad_cl_root.mkdir()
            (bad_cl_root / "CHANGELOG.md").write_text(
                "# Changelog\n\n## [not-semver] - 2026-01-01\n\n- Broken\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid release notes"
            ):
                package_dist._write_release(
                    package_dist.dist_packages(prev_dist),
                    root / "bad-cl-out",
                    "previous",
                    changelog_root=bad_cl_root,
                )

            # Stray empty directory inside Maven repo fails verify_package AND stale_package.
            stray_dir_dist = root / "stray-dir-mvn-dist"
            stray_packed = package_dist.package_maven([staged_repo], stray_dir_dist)
            stray_empty = stray_packed.manifest.parent / "repo/dev/blengine/bleng/0.9.0"
            stray_empty.mkdir(parents=True)
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected Maven payload directory"
            ):
                package_dist.verify_package(stray_packed.manifest.parent)
            v_stray_mvn, _ = package_dist.stale_package(stray_packed.manifest.parent)
            self.assertEqual(v_stray_mvn, "stale")

            # NUL byte in recorded source path raises PackageError (not unverifiable).
            nul_src_pkg = root / "nul-src-pkg"
            nul_src_pkg.mkdir()
            (nul_src_pkg / "manifest.json").write_text(
                json.dumps(
                    {
                        "kind": "npm",
                        "name": "@blengine/tauri-bleng",
                        "version": "1.0.0",
                        "source": "bad\x00path",
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid recorded source path"
            ):
                package_dist.stale_package(nul_src_pkg)

            # render_rn_spm_from_release rejects empty/non-http base_url and './'-prefixed asset.
            spm_src = root / "spm-rel-src"
            write_release_apple(spm_src)
            spm_dist = root / "spm-rel-dist"
            package_dist.package_swiftpm(spm_src, spm_dist, version="1.0.0")
            spm_rel = package_dist.build_release(spm_dist)
            for bad_base in (
                "",
                "/",
                "ftp://example.com/v1",
                "https://example.com?q=1",
            ):
                with self.assertRaisesRegex(
                    package_dist.PackageError, "invalid release base_url"
                ):
                    package_dist.render_rn_spm_from_release(
                        base_url=bad_base, dist=spm_dist
                    )
            idx_path = spm_rel / package_dist.RELEASE_INDEX
            idx_doc = json.loads(idx_path.read_text(encoding="utf-8"))
            for item in idx_doc["assets"]:
                if item.get("kind") == "xcframework":
                    item["asset"] = f"./{item['asset']}"
            idx_path.write_text(json.dumps(idx_doc), encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid xcframework asset"
            ):
                package_dist.render_rn_spm_from_release(
                    base_url="https://example.invalid/v1.0.0", dist=spm_dist
                )

            # 16. Round 14 hardening: malformed IPv6 / trailing ?/# / whitespace / missing-host
            #     base_url rejected; special files (FIFOs) rejected across verify_maven/verify_swiftpm/
            #     check_tree/_deterministic_tarball and pruned by _prune_other_versions; duplicate
            #     Maven coordinates & missing group rejected; _verify_apple_zip validates full CRC-32;
            #     control chars & spaces rejected by _validate_single_segment; stray root entries
            #     rejected by verify_package.
            spm_dist2 = root / "spm-rel-dist2"
            package_dist.package_swiftpm(spm_src, spm_dist2, version="1.0.0")
            package_dist.build_release(spm_dist2)
            for bad_base in (
                "https://[::1",
                "https://example.com/v1?",
                "https://example.com/v1#",
                "https://example.com/v1?/",
                "http://   /v1",
                "https://:8080/v1",
                "https://example.com:notaport/v1",
                "https://example.com/my release",
            ):
                with self.assertRaisesRegex(
                    package_dist.PackageError, "invalid release base_url"
                ):
                    package_dist.render_rn_spm_from_release(
                        base_url=bad_base, dist=spm_dist2
                    )

            # Control chars and whitespace rejected in single-segment version/names.
            for bad_seg in ("0.1.0\nfake", "0.1.0\rfake", "0.1.0  extra", "0.1.0 "):
                with self.assertRaisesRegex(package_dist.PackageError, "invalid"):
                    package_dist._validate_single_segment(bad_seg, "version")

            # Duplicate Maven coordinates and missing group rejected by verify_maven.
            dup_dist = root / "dup-mvn-dist"
            dup_packed = package_dist.package_maven([staged_repo], dup_dist)
            dup_manifest = json.loads(dup_packed.manifest.read_text(encoding="utf-8"))
            dup_manifest["coordinates"] = [
                dup_manifest["coordinates"][0],
                dup_manifest["coordinates"][0],
            ]
            with self.assertRaisesRegex(
                package_dist.PackageError, "duplicate Maven coordinate"
            ):
                package_dist.verify_maven(dup_packed.manifest.parent, dup_manifest)
            no_group_manifest = json.loads(
                dup_packed.manifest.read_text(encoding="utf-8")
            )
            no_group_manifest.pop("group")
            with self.assertRaisesRegex(package_dist.PackageError, "missing group"):
                package_dist.verify_maven(dup_packed.manifest.parent, no_group_manifest)

            # Stray entry at package directory root rejected by verify_package.
            (dup_packed.manifest.parent / "junk.txt").write_text("x", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected entry in package directory"
            ):
                package_dist.verify_package(dup_packed.manifest.parent)
            (dup_packed.manifest.parent / "junk.txt").unlink()

            # Unexpected directory inside SwiftPM payload rejected by verify_swiftpm.
            sw_pkg_dir = spm_dist2 / "bleng-apple" / "1.0.0"
            (sw_pkg_dir / "swiftpm" / "stray_dir").mkdir()
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected directory"
            ):
                package_dist.verify_package(sw_pkg_dir)
            (sw_pkg_dir / "swiftpm" / "stray_dir").rmdir()

            # FIFOs rejected by check_tree, verify_maven, _deterministic_tarball, and pruned cleanly.
            if hasattr(os, "mkfifo"):
                fifo_path = dup_packed.manifest.parent / "repo" / "evil_fifo"
                os.mkfifo(fifo_path)
                try:
                    with self.assertRaisesRegex(package_dist.PackageError, "special"):
                        package_dist.verify_package(dup_packed.manifest.parent)
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "refusing to archive special file"
                    ):
                        package_dist._deterministic_tarball(
                            dup_packed.manifest.parent / "repo",
                            root / "fifo.tar.gz",
                        )
                finally:
                    fifo_path.unlink()
                prune_fifo_dir = root / "prune-fifo"
                (prune_fifo_dir / "1.0.0").mkdir(parents=True)
                os.mkfifo(prune_fifo_dir / "stale_fifo")
                package_dist._prune_other_versions(prune_fifo_dir / "1.0.0", "1.0.0")
                self.assertFalse((prune_fifo_dir / "stale_fifo").exists())

            # _verify_apple_zip reads full member stream and rejects bad CRC-32 past byte 1.
            crc_zip_path = (
                spm_dist2 / "release" / "1.0.0" / "BlengFfiNative-1.0.0.xcframework.zip"
            )
            bad_crc_zip = root / "BlengFfiNative-1.0.0-badcrc.xcframework.zip"
            with (
                zipfile.ZipFile(crc_zip_path, "r") as src_zf,
                zipfile.ZipFile(
                    bad_crc_zip, "w", compression=zipfile.ZIP_STORED
                ) as dst_zf,
            ):
                for info in src_zf.infolist():
                    data = src_zf.read(info.filename)
                    if info.filename.endswith(".a"):
                        data = b"A" * 64
                    dst_zf.writestr(info.filename, data)
            raw_crc = bytearray(bad_crc_zip.read_bytes())
            # Flip a byte near the end of the 64-byte stored .a payload (leaving byte 0 valid).
            marker_pos = raw_crc.index(b"A" * 64)
            raw_crc[marker_pos + 50] ^= 0xFF
            bad_crc_zip.write_bytes(bytes(raw_crc))
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid XCFramework ZIP"
            ):
                package_dist._verify_apple_zip(bad_crc_zip)

            # 17. Round 15 hardening: _deterministic_tarball emits REGTYPE (not LNKTYPE) for
            #     hardlinked files; _npm_payload rejects FIFO tarball (no hang), tampered links/
            #     empty dirs, and stray package root entries; package_swiftpm wraps FIFO copytree
            #     into PackageError; verify_swiftpm validates package.name & manifest path;
            #     _verify_maven_release_archive / discover_coordinates reject control chars in
            #     extract_to / coordinates; _verify_apple_zip rejects dict SupportedArchitectures.
            hl_dir = root / "hardlink-tree"
            hl_dir.mkdir()
            (hl_dir / "a.txt").write_text("same", encoding="utf-8")
            os.link(hl_dir / "a.txt", hl_dir / "b.txt")
            hl_tgz = root / "hardlink.tar.gz"
            package_dist._deterministic_tarball(hl_dir, hl_tgz)
            with tarfile.open(hl_tgz) as tf:
                members = tf.getmembers()
                self.assertFalse(any(m.islnk() for m in members))
                package_dist._validate_tar_members(
                    tf, root_name=hl_dir.name, label=hl_tgz.name
                )

            # _npm_payload / stale_package rejects FIFO tarball without hanging, stray root file,
            # and appended symlink / stray empty dir in tarball.
            pub_stale_dist = root / "pub-stale-r15"
            pub_stale_packed = package_dist.package_pub(
                package_dist.PROJECT_ROOT / "integrations" / "flutter-bleng",
                pub_stale_dist,
            )
            pub_stale_dir = pub_stale_packed.manifest.parent
            # Stray file at package root -> PackageError.
            (pub_stale_dir / "stray.txt").write_text("x", encoding="utf-8")
            with self.assertRaisesRegex(
                package_dist.PackageError, "unexpected entry in package directory"
            ):
                package_dist.stale_package(pub_stale_dir)
            (pub_stale_dir / "stray.txt").unlink()
            # Appended empty dir inside pub tarball -> stale (not fresh).
            orig_pub_bytes = pub_stale_packed.tarball.read_bytes()
            empty_dir_tgz = root / "empty-dir-pub.tar.gz"
            with (
                tarfile.open(fileobj=io.BytesIO(orig_pub_bytes), mode="r:gz") as src_tf,
                tarfile.open(empty_dir_tgz, "w:gz") as dst_tf,
            ):
                for m in src_tf.getmembers():
                    dst_tf.addfile(m, src_tf.extractfile(m))
                d_info = tarfile.TarInfo("flutter_bleng/stray_empty")
                d_info.type = tarfile.DIRTYPE
                dst_tf.addfile(d_info)
            pub_stale_packed.tarball.write_bytes(empty_dir_tgz.read_bytes())
            v_emp, _ = package_dist.stale_package(pub_stale_dir)
            self.assertEqual(v_emp, "stale")
            # FIFO replacing tarball -> PackageError immediately (no hang).
            if hasattr(os, "mkfifo"):
                pub_stale_packed.tarball.unlink()
                os.mkfifo(pub_stale_packed.tarball)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "non-regular tarball"
                    ):
                        package_dist.stale_package(pub_stale_dir)
                finally:
                    pub_stale_packed.tarball.unlink()
                    pub_stale_packed.tarball.write_bytes(orig_pub_bytes)

                # FIFO in SwiftPM source dir -> PackageError (not raw shutil.Error).
                fifo_sw_src = root / "fifo-sw-src"
                write_swift_package(fifo_sw_src)
                os.mkfifo(fifo_sw_src / "stray_fifo")
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot stage SwiftPM source"
                    ):
                        package_dist.package_swiftpm(fifo_sw_src, root / "fifo-sw-dist")
                finally:
                    (fifo_sw_src / "stray_fifo").unlink()

            # verify_swiftpm rejects invalid package.name / manifest path smuggling stray dir.
            bad_sw_manifest = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            bad_sw_manifest["package"]["name"] = "BlengFfi/stray_empty"
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid SwiftPM package name"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, bad_sw_manifest)

            # _verify_maven_release_archive rejects newline in extract_to.
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid Maven extract_to"
            ):
                package_dist._verify_maven_release_archive(
                    bad_mvn_ver,
                    {
                        "extract_to": "repo\n",
                        "coordinates": ["dev.blengine:bleng:1.0.0"],
                    },
                    version="1.0.0",
                    complete=False,
                )

            # discover_coordinates rejects newline in Maven group segment.
            bad_coord_repo = root / "bad-coord-repo"
            bad_coord_dir = bad_coord_repo / "dev" / "blen\ngine" / "bleng" / "1.0.0"
            bad_coord_dir.mkdir(parents=True)
            (bad_coord_dir / "bleng-1.0.0.pom").write_text(
                "<project/>", encoding="utf-8"
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid Maven coordinate segment"
            ):
                package_dist.discover_coordinates(bad_coord_repo)

            # _verify_apple_zip rejects <dict> SupportedArchitectures in Info.plist.
            dict_arch_zip = root / "BlengFfiNative-1.0.0-dictarch.xcframework.zip"
            with (
                zipfile.ZipFile(crc_zip_path, "r") as src_zf,
                zipfile.ZipFile(dict_arch_zip, "w") as dst_zf,
            ):
                for info in src_zf.infolist():
                    data = src_zf.read(info.filename)
                    if info.filename.endswith("Info.plist"):
                        doc = plistlib.loads(data)
                        doc["AvailableLibraries"][0]["SupportedArchitectures"] = {
                            arch: "bogus"
                            for arch in doc["AvailableLibraries"][0][
                                "SupportedArchitectures"
                            ]
                        }
                        data = plistlib.dumps(doc)
                    dst_zf.writestr(info.filename, data)
            with self.assertRaisesRegex(
                package_dist.PackageError, "invalid XCFramework slice"
            ):
                package_dist._verify_apple_zip(dict_arch_zip)

            # 18. Round 16 hardening: package_swiftpm prunes empty dirs so verify_swiftpm passes;
            #     package_maven validates checksum sidecars; check_tree fails closed on unreadable
            #     build-facing files; verify_swiftpm rejects empty/duplicate slices; unreadable
            #     tarball/payload raises PackageError (not PermissionError); PUB_EXCLUDED_DIRS /
            #     PUB_EXCLUDED_FILES enforced uniformly on files and directories.
            empty_dir_sw_src = root / "empty-dir-sw-src"
            write_swift_package(empty_dir_sw_src)
            (empty_dir_sw_src / "Sources" / "EmptyDir").mkdir(parents=True)
            (empty_dir_sw_src / "Sources" / "OnlyDsStore").mkdir(parents=True)
            (empty_dir_sw_src / "Sources" / "OnlyDsStore" / ".DS_Store").write_bytes(
                b"x"
            )
            empty_dir_sw_dist = root / "empty-dir-sw-dist"
            packed_empty_sw = package_dist.package_swiftpm(
                empty_dir_sw_src, empty_dir_sw_dist, version="1.0.0"
            )
            package_dist.verify_package(packed_empty_sw.manifest.parent)

            # package_maven rejects invalid/orphan checksum sidecars.
            bad_sidecar_repo = root / "bad-sidecar-repo"
            write_maven_repo(bad_sidecar_repo, [("dev.blengine", "bleng", "1.0.0")])
            (
                bad_sidecar_repo / "dev/blengine/bleng/1.0.0/bleng-1.0.0.pom.sha256"
            ).write_text("0" * 64 + "\n", encoding="utf-8")
            with self.assertRaisesRegex(package_dist.PackageError, "checksum mismatch"):
                package_dist.package_maven([bad_sidecar_repo], root / "bad-sc-dist")

            # verify_swiftpm rejects empty slices list and duplicate slice identifiers.
            empty_slice_manifest = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            empty_slice_manifest["package"]["binary_targets"][0]["slices"] = []
            with self.assertRaisesRegex(
                package_dist.PackageError, "empty binary_target slices"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, empty_slice_manifest)
            dup_slice_manifest = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            s0 = dup_slice_manifest["package"]["binary_targets"][0]["slices"][0]
            dup_slice_manifest["package"]["binary_targets"][0]["slices"] = [s0, s0]
            with self.assertRaisesRegex(
                package_dist.PackageError, "duplicate slice identifier"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, dup_slice_manifest)

            # verify_pub rejects directory named local.properties and file named apple.
            for bad_entry, is_dir, expected_pat in [
                (
                    "flutter_bleng/android/local.properties/leak.txt",
                    False,
                    "excluded pub file",
                ),
                ("flutter_bleng/lib/apple", False, "excluded pub directory"),
            ]:
                bad_pub2 = root / f"bad-pub-r16-{abs(hash(bad_entry))}.tar.gz"
                with (
                    tarfile.open(packed_pub.tarball, "r:gz") as src_tf,
                    tarfile.open(bad_pub2, "w:gz") as dst_tf,
                ):
                    for member in src_tf.getmembers():
                        dst_tf.addfile(member, src_tf.extractfile(member))
                    extra = tarfile.TarInfo(bad_entry)
                    extra.size = 1
                    dst_tf.addfile(extra, io.BytesIO(b"x"))
                bad_m2 = dict(
                    pub_manifest,
                    tarball=bad_pub2.name,
                    sha256=package_dist.sha256(bad_pub2),
                    bytes=bad_pub2.stat().st_size,
                )
                with self.assertRaisesRegex(package_dist.PackageError, expected_pat):
                    package_dist.verify_pub(root, bad_m2)

            # Unreadable build-facing file in check_tree and unreadable tarball in verify_package.
            if os.geteuid() != 0:
                unreadable_tree = root / "unreadable-tree"
                unreadable_tree.mkdir()
                unreadable_swift = unreadable_tree / "Package.swift"
                unreadable_swift.write_text("/Users/secret/path\n", encoding="utf-8")
                os.chmod(unreadable_swift, 0o000)
                try:
                    viols = package_dist.check_tree(unreadable_tree)
                    self.assertTrue(
                        any("unreadable build-facing file" in v for v in viols)
                    )
                finally:
                    os.chmod(unreadable_swift, 0o644)

                os.chmod(pub_stale_packed.tarball, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot read"
                    ):
                        package_dist.verify_package(pub_stale_dir)
                finally:
                    os.chmod(pub_stale_packed.tarball, 0o644)

            # 19. Round 17 hardening: unreadable (0o111/0o000) subdirs fail closed across
            #     check_tree, _deterministic_tarball, _deterministic_zip, verify_maven,
            #     framework_slices, discover_coordinates, verify_release, render_rn_spm_from_release,
            #     package_pub, package_swiftpm, verify_package, and stale_package; verify_swiftpm
            #     binds slice library & bytes and cross-checks Package.swift.
            # verify_swiftpm rejects unbound slice library (Info.plist), bad bytes, non-canonical
            # binary_target path, and missing binary_targets vs Package.swift.
            unbound_sw_manifest = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            plist_path = (
                sw_pkg_dir / "swiftpm/BlengFfi/BlengFfiNative.xcframework/Info.plist"
            )
            unbound_sw_manifest["package"]["binary_targets"][0]["slices"][0][
                "library"
            ] = "BlengFfi/BlengFfiNative.xcframework/Info.plist"
            unbound_sw_manifest["package"]["binary_targets"][0]["slices"][0][
                "sha256"
            ] = package_dist.sha256(plist_path)
            with self.assertRaisesRegex(package_dist.PackageError, "library mismatch"):
                package_dist.verify_swiftpm(sw_pkg_dir, unbound_sw_manifest)

            bad_bytes_sw = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            bad_bytes_sw["package"]["binary_targets"][0]["slices"][0]["bytes"] = -1
            with self.assertRaisesRegex(
                package_dist.PackageError, "malformed slice entry"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, bad_bytes_sw)

            noncanon_sw = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            noncanon_sw["package"]["binary_targets"][0]["path"] = (
                "BlengFfi/BlengFfiNative.xcframework/"
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "non-canonical binary_target path"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, noncanon_sw)

            empty_targets_sw = json.loads(
                (sw_pkg_dir / "manifest.json").read_text(encoding="utf-8")
            )
            empty_targets_sw["package"]["binary_targets"] = []
            with self.assertRaisesRegex(
                package_dist.PackageError, "binary_targets .* != Package.swift"
            ):
                package_dist.verify_swiftpm(sw_pkg_dir, empty_targets_sw)

            if os.geteuid() != 0:
                # 0o111 coord dir hides unlisted file from rglob; _walk_tree must fail closed.
                xonly_dist = root / "xonly-mvn-dist"
                xonly_packed = package_dist.package_maven([staged_repo], xonly_dist)
                xonly_coord = (
                    xonly_packed.manifest.parent / "repo/dev/blengine/bleng/1.0.0"
                )
                (xonly_coord / "evil.jar").write_bytes(b"bad")
                os.chmod(xonly_coord, 0o111)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot read directory"
                    ):
                        package_dist.verify_package(xonly_packed.manifest.parent)
                finally:
                    os.chmod(xonly_coord, 0o755)

                # Unreadable subdir in check_tree, _deterministic_tarball, _deterministic_zip.
                unreadable_parent = root / "unreadable-parent"
                (unreadable_parent / "sub").mkdir(parents=True)
                (unreadable_parent / "sub" / "Package.swift").write_text(
                    "/Users/secret/path\n", encoding="utf-8"
                )
                os.chmod(unreadable_parent / "sub", 0o000)
                try:
                    self.assertTrue(
                        any(
                            "unreadable directory" in v
                            for v in package_dist.check_tree(unreadable_parent)
                        )
                    )
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot read directory"
                    ):
                        package_dist._deterministic_tarball(
                            unreadable_parent, root / "u.tar.gz"
                        )
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot read directory"
                    ):
                        package_dist._deterministic_zip(
                            unreadable_parent, root / "u.zip"
                        )
                finally:
                    os.chmod(unreadable_parent / "sub", 0o755)

                # 0o000 release version dir / package dir / pub source / swift source -> PackageError.
                rel_v_dir = spm_dist2 / "release" / "1.0.0"
                os.chmod(rel_v_dir, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.verify_release(spm_dist2)
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.render_rn_spm_from_release(
                            base_url="https://example.invalid/v1.0.0", dist=spm_dist2
                        )
                finally:
                    os.chmod(rel_v_dir, 0o755)

                os.chmod(xonly_packed.manifest.parent, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.verify_package(xonly_packed.manifest.parent)
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.stale_package(xonly_packed.manifest.parent)
                finally:
                    os.chmod(xonly_packed.manifest.parent, 0o755)

                os.chmod(stage_pkg_src, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.package_pub(stage_pkg_src, root / "u-pub-dist")
                finally:
                    os.chmod(stage_pkg_src, 0o755)

                os.chmod(sw_src, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.package_swiftpm(sw_src, root / "u-sw-dist")
                finally:
                    os.chmod(sw_src, 0o755)

            # 20. Round 18 hardening: duplicate .binaryTarget in Package.swift rejected;
            #     0o444 dist/release and android_audit.audit_maven wrapped; 0o000 parent on
            #     package_maven/package_swiftpm/main wrapped; 0o555 empty dir pruned cleanly in
            #     package_swiftpm; FIFO package.json fails fast (no hang) in package_npm.
            dup_bt_src = root / "dup-bt-swift-src"
            write_swift_package(dup_bt_src)
            pkg_swift = dup_bt_src / "Package.swift"
            pkg_swift.write_text(
                pkg_swift.read_text(encoding="utf-8").replace(
                    'path: "BlengFfiNative.xcframework"\n        ),',
                    'path: "BlengFfiNative.xcframework"\n        ),\n'
                    '        .binaryTarget(\n            name: "BlengFfiNative",\n'
                    '            path: "Other.xcframework"\n        ),',
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                package_dist.PackageError, "duplicate binaryTarget"
            ):
                package_dist.read_swift_package(dup_bt_src)

            if hasattr(os, "mkfifo"):
                fifo_npm_src = root / "fifo-npm-src"
                fifo_npm_src.mkdir()
                os.mkfifo(fifo_npm_src / "package.json")
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "not a regular file"
                    ):
                        package_dist.package_npm(fifo_npm_src, root / "fifo-npm-dist")
                finally:
                    (fifo_npm_src / "package.json").unlink()

            if os.geteuid() != 0:
                rel_root_444 = spm_dist2 / "release"
                os.chmod(rel_root_444, 0o444)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot read release directory"
                    ):
                        package_dist.verify_release(spm_dist2)
                finally:
                    os.chmod(rel_root_444, 0o755)

                mvn_444 = root / "mvn-444"
                write_maven_repo(mvn_444, [("dev.blengine", "bleng", "1.0.0")])
                os.chmod(mvn_444, 0o444)
                try:
                    with self.assertRaisesRegex(RuntimeError, "cannot inspect"):
                        android_audit.audit_maven(mvn_444, version="1.0.0")
                finally:
                    os.chmod(mvn_444, 0o755)

                locked_parent = root / "locked-parent"
                locked_parent.mkdir()
                os.chmod(locked_parent, 0o000)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.package_maven(
                            [locked_parent / "repo"], root / "lp-mvn-dist"
                        )
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "cannot inspect"
                    ):
                        package_dist.package_swiftpm(
                            locked_parent / "sw", root / "lp-sw-dist"
                        )
                finally:
                    os.chmod(locked_parent, 0o755)

                ro_sw_src = root / "ro-sw-src"
                write_swift_package(ro_sw_src)
                ro_holder = ro_sw_src / "Sources" / "RoHolder"
                (ro_holder / "EmptyChild").mkdir(parents=True)
                os.chmod(ro_holder, 0o555)
                try:
                    ro_packed_sw = package_dist.package_swiftpm(
                        ro_sw_src, root / "ro-sw-dist", version="1.0.0"
                    )
                    package_dist.verify_package(ro_packed_sw.manifest.parent)
                finally:
                    os.chmod(ro_holder, 0o755)

            # 21. Round 19 hardening: render_rn_spm_from_release & main spm-release --out refuse
            #     FIFO/symlink manifests without hanging; audit_maven wraps empty 0o444 dirs and
            #     missing/directory artifacts as RuntimeError; package_swiftpm normalizes 0o555
            #     root dir so subsequent version-bump pruning succeeds cleanly.
            if hasattr(os, "mkfifo"):
                fifo_spm_in = root / "fifo-Package.swift"
                os.mkfifo(fifo_spm_in)
                fifo_spm_out = root / "fifo-out-Package.swift"
                os.mkfifo(fifo_spm_out)
                try:
                    with self.assertRaisesRegex(
                        package_dist.PackageError, "not a regular file"
                    ):
                        package_dist.render_rn_spm_from_release(
                            base_url="https://example.invalid/v1.0.0",
                            dist=spm_dist2,
                            manifest=fifo_spm_in,
                        )
                    err_spm = io.StringIO()
                    with contextlib.redirect_stderr(err_spm):
                        rc_fifo = package_dist.main(
                            [
                                "spm-release",
                                "--base-url",
                                "https://example.invalid/v1.0.0",
                                "--dist",
                                str(spm_dist2),
                                "--out",
                                str(fifo_spm_out),
                            ]
                        )
                    self.assertEqual(rc_fifo, 1)
                    self.assertIn("not a regular file", err_spm.getvalue())
                finally:
                    fifo_spm_in.unlink()
                    fifo_spm_out.unlink()

            if os.geteuid() != 0:
                empty_444 = root / "empty-444-mvn"
                empty_444.mkdir()
                os.chmod(empty_444, 0o444)
                try:
                    with self.assertRaisesRegex(RuntimeError, "cannot inspect"):
                        android_audit.audit_maven(empty_444, version="1.0.0")
                finally:
                    os.chmod(empty_444, 0o755)

                dir_pom_mvn = root / "dir-pom-mvn"
                write_maven_repo(dir_pom_mvn, [("dev.blengine", "bleng", "1.0.0")])
                pom_file = dir_pom_mvn / "dev/blengine/bleng/1.0.0/bleng-1.0.0.pom"
                pom_file.unlink()
                with self.assertRaisesRegex(RuntimeError, "missing Maven artifact"):
                    android_audit.audit_maven(dir_pom_mvn, version="1.0.0")
                pom_file.mkdir()
                with self.assertRaisesRegex(RuntimeError, "unexpected Maven directory"):
                    android_audit.audit_maven(dir_pom_mvn, version="1.0.0")

                # 0o555 SwiftPM root packs v1.0.0 and cleanly prunes v1.0.0 on bump to v2.0.0.
                ro_root_sw = root / "ro-root-sw-src"
                write_swift_package(ro_root_sw)
                ro_root_dist = root / "ro-root-sw-dist"
                os.chmod(ro_root_sw, 0o555)
                try:
                    p1 = package_dist.package_swiftpm(
                        ro_root_sw, ro_root_dist, version="1.0.0"
                    )
                    p2 = package_dist.package_swiftpm(
                        ro_root_sw, ro_root_dist, version="2.0.0"
                    )
                    self.assertFalse(p1.manifest.parent.exists())
                    package_dist.verify_package(p2.manifest.parent)
                finally:
                    os.chmod(ro_root_sw, 0o755)

            # 22. Round 20 hardening: android_audit rejects unexpected Maven directories (including
            #     empty 0o444 dirs and dir-named sidecars) and duplicate XML tags in maven-metadata.xml
            #     and POM.
            dup_meta = root / "dup-maven-metadata.xml"
            dup_meta.write_text(
                "<metadata>"
                "<groupId>dev.blengine</groupId><groupId>evil.group</groupId>"
                "<artifactId>bleng</artifactId>"
                "<versioning><latest>1.0.0</latest><release>1.0.0</release>"
                "<versions><version>1.0.0</version></versions></versioning>"
                "</metadata>",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "unexpected coordinate"):
                android_audit.validate_maven_metadata(
                    dup_meta, group="dev.blengine", artifact="bleng", version="1.0.0"
                )
            dup_ver_meta = root / "dup-ver-maven-metadata.xml"
            dup_ver_meta.write_text(
                "<metadata><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                "<versioning><latest>1.0.0</latest><release>1.0.0</release>"
                "<versions><version>1.0.0</version></versions></versioning>"
                "<versioning><latest>9.9.9</latest><release>9.9.9</release>"
                "<versions><version>9.9.9</version></versions></versioning></metadata>",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "duplicate versioning"):
                android_audit.validate_maven_metadata(
                    dup_ver_meta,
                    group="dev.blengine",
                    artifact="bleng",
                    version="1.0.0",
                )

            extra_dir_mvn = root / "extra-dir-mvn"
            write_maven_repo(extra_dir_mvn, [("dev.blengine", "bleng", "1.0.0")])
            (extra_dir_mvn / "dev/blengine/bleng/0.0.1").mkdir(parents=True)
            with self.assertRaisesRegex(RuntimeError, "unexpected Maven directory"):
                android_audit.audit_maven(extra_dir_mvn, version="1.0.0")

            dup_pom_mvn = root / "dup-pom-mvn"
            write_maven_repo(dup_pom_mvn, [("dev.blengine", "bleng", "1.0.0")])
            dup_pom = dup_pom_mvn / "dev/blengine/bleng/1.0.0/bleng-1.0.0.pom"
            dup_pom.write_text(
                "<project>"
                "<groupId>dev.blengine</groupId><groupId>evil.group</groupId>"
                "<artifactId>bleng</artifactId><version>1.0.0</version>"
                "<packaging>aar</packaging></project>",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "dependency-free"):
                android_audit.audit_maven(dup_pom_mvn, version="1.0.0")

            # 23. Round 21 hardening: dot-prefixed sidecar (`..sha256`) raises RuntimeError (not
            #     ValueError); empty/mixed-content/namespaced XML elements rejected in metadata &
            #     POM; POM `<relocation>` rejected; duplicate JSON keys and `component.url`
            #     rejected in Gradle `.module`.
            with self.assertRaisesRegex(
                RuntimeError, "invalid Maven checksum sidecar name"
            ):
                android_audit.validate_checksum_sidecar(root / "..sha256")

            for xml_name, xml_body in [
                (
                    "empty-latest.xml",
                    (
                        "<metadata><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                        "<versioning><latest/><release>1.0.0</release>"
                        "<versions><version>1.0.0</version></versions></versioning></metadata>"
                    ),
                ),
                (
                    "ns-smuggle.xml",
                    (
                        "<metadata><groupId>dev.blengine</groupId>"
                        '<groupId xmlns="http://maven.apache.org/METADATA/1.1.0">com.evil</groupId>'
                        "<artifactId>bleng</artifactId><versioning>"
                        "<versions><version>1.0.0</version></versions></versioning></metadata>"
                    ),
                ),
                (
                    "mixed-content.xml",
                    (
                        "<metadata><groupId>dev.blengine<x/>.evil</groupId><artifactId>bleng</artifactId>"
                        "<versioning><versions><version>1.0.0</version></versions></versioning></metadata>"
                    ),
                ),
            ]:
                bad_xml = root / xml_name
                bad_xml.write_text(xml_body, encoding="utf-8")
                with self.assertRaises(RuntimeError):
                    android_audit.validate_maven_metadata(
                        bad_xml, group="dev.blengine", artifact="bleng", version="1.0.0"
                    )

            reloc_mvn = root / "reloc-mvn"
            write_maven_repo(reloc_mvn, [("dev.blengine", "bleng", "1.0.0")])
            (reloc_mvn / "dev/blengine/bleng/1.0.0/bleng-1.0.0.pom").write_text(
                "<project><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                "<version>1.0.0</version><packaging>aar</packaging>"
                "<distributionManagement><relocation><groupId>com.evil</groupId>"
                "<artifactId>trojan</artifactId><version>1.0.0</version></relocation>"
                "</distributionManagement></project>",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "dependency-free"):
                android_audit.audit_maven(reloc_mvn, version="1.0.0")

            mod_mvn = root / "mod-mvn"
            write_maven_repo(mod_mvn, [("dev.blengine", "bleng", "1.0.0")])
            mod_pom = mod_mvn / "dev/blengine/bleng/1.0.0/bleng-1.0.0.pom"
            mod_pom.write_text(
                "<project><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                "<version>1.0.0</version><packaging>aar</packaging></project>",
                encoding="utf-8",
            )
            mod_file = mod_mvn / "dev/blengine/bleng/1.0.0/bleng-1.0.0.module"
            mod_file.write_text(
                '{"component":{"group":"dev.blengine","module":"bleng","version":"1.0.0"},'
                '"variants":[],"variants":[]}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "invalid Android Maven metadata"):
                android_audit.audit_maven(mod_mvn, version="1.0.0")
            mod_file.write_text(
                json.dumps(
                    {
                        "component": {
                            "group": "dev.blengine",
                            "module": "bleng",
                            "version": "1.0.0",
                            "url": "../../evil/1.0/evil-1.0.module",
                        },
                        "variants": [],
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                RuntimeError, "unexpected Gradle module coordinate"
            ):
                android_audit.audit_maven(mod_mvn, version="1.0.0")

            # 24. Round 22 hardening: validate_manifest rejects uses-permission-sdk-m, duplicate
            #     uses-feature / service / application, and non-manifest roots; validate_aar_payload
            #     CRC-checks optional R.txt / aar-metadata.properties and rejects non-LF line-breaks
            #     in proguard.txt.
            from tools.tests.packaging.release_fixtures import (
                MANIFEST as VALID_AAR_MANIFEST,
            )
            from tools.tests.packaging.release_fixtures import (
                write_release_android,
            )

            for bad_manifest in (
                VALID_AAR_MANIFEST.replace(
                    "</manifest>",
                    '<uses-permission-sdk-m android:name="android.permission.BLUETOOTH_SCAN"/></manifest>',
                ),
                VALID_AAR_MANIFEST.replace(
                    "</manifest>",
                    '<uses-feature android:name="android.hardware.bluetooth_le" android:required="true"/></manifest>',
                ),
                VALID_AAR_MANIFEST.replace(
                    "</application>",
                    '<service android:name="dev.blengine.bleng.rust.CompanionDeviceService" android:exported="true"/></application>',
                ),
                VALID_AAR_MANIFEST.replace("<manifest ", "<not-manifest ").replace(
                    "</manifest>", "</not-manifest>"
                ),
            ):
                with self.assertRaisesRegex(
                    RuntimeError, "unexpected AAR companion manifest"
                ):
                    android_audit.validate_manifest(bad_manifest.encode("utf-8"))

            # Corrupt R.txt and \x0b line-break smuggling in proguard.txt rejected by validate_aar_payload.
            aar_repo = root / "r22-aar-repo"
            write_release_android(aar_repo, "1.0.0")
            good_aar = aar_repo / "dev/blengine/bleng/1.0.0/bleng-1.0.0.aar"
            corrupt_r_aar = root / "corrupt-r.aar"
            with (
                zipfile.ZipFile(good_aar, "r") as src_zf,
                zipfile.ZipFile(
                    corrupt_r_aar, "w", compression=zipfile.ZIP_STORED
                ) as dst_zf,
            ):
                for info in src_zf.infolist():
                    dst_zf.writestr(info.filename, src_zf.read(info.filename))
                dst_zf.writestr("R.txt", b"VALID_R_TXT_BYTES")
            raw_r = bytearray(corrupt_r_aar.read_bytes())
            r_pos = raw_r.index(b"VALID_R_TXT_BYTES")
            raw_r[r_pos + 3] ^= 0xFF
            with (
                zipfile.ZipFile(io.BytesIO(bytes(raw_r))) as zf,
                self.assertRaisesRegex(RuntimeError, "corrupt AAR archive payload"),
            ):
                android_audit.validate_aar_payload(zf)

            vt_rules_aar = root / "vt-rules.aar"
            with (
                zipfile.ZipFile(good_aar, "r") as src_zf,
                zipfile.ZipFile(vt_rules_aar, "w") as dst_zf,
            ):
                for info in src_zf.infolist():
                    data = src_zf.read(info.filename)
                    if info.filename == "proguard.txt":
                        data = (
                            b"# note\x0b-keep class dev.blengine.bleng.rust.** { *; }\n"
                        )
                    dst_zf.writestr(info.filename, data)
            with (
                zipfile.ZipFile(vt_rules_aar) as zf,
                self.assertRaisesRegex(RuntimeError, "unsupported line-break"),
            ):
                android_audit.validate_aar_payload(zf)

            # 25. Round 23 hardening: validate_manifest checks <manifest> and <uses-sdk> attributes;
            #     ZIP file_size truncation, unreferenced LFHs, and negative/ZIP64 offsets fail closed;
            #     audit_maven checks .module secondary hashes/size/capabilities and POM <repositories>;
            #     validate_aar_payload rejects truncated 19-byte ELF files.
            for bad_attr_manifest in (
                VALID_AAR_MANIFEST.replace(
                    "<manifest ", '<manifest package="com.attacker.evil" '
                ),
                VALID_AAR_MANIFEST.replace(
                    "<manifest ", '<manifest android:sharedUserId="android.uid.system" '
                ),
                VALID_AAR_MANIFEST.replace(
                    "<uses-feature",
                    '<uses-sdk android:minSdkVersion="31" android:maxSdkVersion="30"/><uses-feature',
                ),
            ):
                with self.assertRaisesRegex(
                    RuntimeError, "unexpected AAR companion manifest"
                ):
                    android_audit.validate_manifest(bad_attr_manifest.encode("utf-8"))

            # Truncated 19-byte ELF rejected by validate_aar_payload.
            short_elf_aar = root / "short-elf.aar"
            with (
                zipfile.ZipFile(good_aar, "r") as src_zf,
                zipfile.ZipFile(short_elf_aar, "w") as dst_zf,
            ):
                for info in src_zf.infolist():
                    data = src_zf.read(info.filename)
                    if info.filename.endswith(".so"):
                        data = data[:19]
                    dst_zf.writestr(info.filename, data)
            with (
                zipfile.ZipFile(short_elf_aar) as zf,
                self.assertRaisesRegex(RuntimeError, "wrong ELF"),
            ):
                android_audit.validate_aar_payload(zf)

            # Unreferenced prepended LFH rejected by validate_aar_payload.
            import struct

            evil_name = b"jni/arm64-v8a/libevil.so"
            evil_lfh = (
                b"PK\x03\x04"
                + struct.pack("<HHHHHIIIHH", 20, 0, 0, 0, 0, 0, 0, 0, len(evil_name), 0)
                + evil_name
            )
            good_raw = good_aar.read_bytes()
            # Shift CD offsets in CD and EOCD by len(evil_lfh) so ZipFile opens with concat == 0.
            eocd_pos = good_raw.rfind(b"PK\x05\x06")
            cd_size, cd_off = struct.unpack(
                "<II", good_raw[eocd_pos + 12 : eocd_pos + 20]
            )
            cd_bytes = bytearray(good_raw[cd_off : cd_off + cd_size])
            pos = 0
            while pos < len(cd_bytes):
                nlen, elen, clen = struct.unpack("<HHH", cd_bytes[pos + 28 : pos + 34])
                old_off = struct.unpack("<I", cd_bytes[pos + 42 : pos + 46])[0]
                cd_bytes[pos + 42 : pos + 46] = struct.pack(
                    "<I", old_off + len(evil_lfh)
                )
                pos += 46 + nlen + elen + clen
            new_eocd = bytearray(good_raw[eocd_pos:])
            new_eocd[16:20] = struct.pack("<I", cd_off + len(evil_lfh))
            smuggled_aar = (
                evil_lfh + good_raw[:cd_off] + bytes(cd_bytes) + bytes(new_eocd)
            )
            with (
                zipfile.ZipFile(io.BytesIO(smuggled_aar)) as zf,
                self.assertRaisesRegex(RuntimeError, "unreferenced or misaligned LFH"),
            ):
                android_audit.validate_aar_payload(zf)

            # Deflated file_size truncation on proguard.txt rejected by validate_aar_payload.
            trunc_pg_aar = root / "trunc-pg.aar"
            benign_pg = b"-keep class dev.blengine.bleng.rust.** { *; }\n"
            evil_pg = benign_pg + b"-dontobfuscate\n"
            with (
                zipfile.ZipFile(good_aar, "r") as src_zf,
                zipfile.ZipFile(
                    trunc_pg_aar, "w", compression=zipfile.ZIP_DEFLATED
                ) as dst_zf,
            ):
                for info in src_zf.infolist():
                    data = (
                        evil_pg
                        if info.filename == "proguard.txt"
                        else src_zf.read(info.filename)
                    )
                    dst_zf.writestr(info.filename, data)
            import zlib

            pg_raw = bytearray(trunc_pg_aar.read_bytes())
            # Patch BOTH LFH and CD file_size/CRC for proguard.txt to benign_pg's values.
            with zipfile.ZipFile(io.BytesIO(bytes(pg_raw))) as zf:
                pg_info = zf.getinfo("proguard.txt")
                fake_crc_le = struct.pack("<I", zlib.crc32(benign_pg) & 0xFFFFFFFF)
                fake_sz_le = struct.pack("<I", len(benign_pg))
                lfh_off = pg_info.header_offset
                pg_raw[lfh_off + 14 : lfh_off + 18] = fake_crc_le
                pg_raw[lfh_off + 22 : lfh_off + 26] = fake_sz_le
                cd_pos = pg_raw.index(b"PK\x01\x02", zf.start_dir)
                while cd_pos < len(pg_raw):
                    if pg_raw[cd_pos : cd_pos + 4] != b"PK\x01\x02":
                        break
                    nl, el, cl = struct.unpack(
                        "<HHH", pg_raw[cd_pos + 28 : cd_pos + 34]
                    )
                    nm = pg_raw[cd_pos + 46 : cd_pos + 46 + nl]
                    if nm == b"proguard.txt":
                        pg_raw[cd_pos + 16 : cd_pos + 20] = fake_crc_le
                        pg_raw[cd_pos + 24 : cd_pos + 28] = fake_sz_le
                        break
                    cd_pos += 46 + nl + el + cl
            with (
                zipfile.ZipFile(io.BytesIO(bytes(pg_raw))) as zf,
                self.assertRaisesRegex(
                    RuntimeError, "DEFLATE stream exceeds declared file_size"
                ),
            ):
                android_audit.validate_aar_payload(zf)

            # POM <repositories> and .module tampered sha512/capabilities rejected by audit_maven.
            r23_mvn = root / "r23-mvn"
            r23_aar = write_release_android(r23_mvn, "1.0.0")
            r23_mod = r23_aar.with_suffix(".module")
            mod_doc = json.loads(r23_mod.read_text(encoding="utf-8"))
            mod_doc["variants"][0]["files"][0]["sha512"] = "0" * 128
            r23_mod.write_text(json.dumps(mod_doc), encoding="utf-8")
            with self.assertRaisesRegex(RuntimeError, "expected only the audited AAR"):
                android_audit.audit_maven(r23_mvn, version="1.0.0")
            mod_doc["variants"][0]["files"][0].pop("sha512")
            mod_doc["variants"][0]["capabilities"] = [
                {"group": "com.evil", "name": "cap", "version": "1.0"}
            ]
            r23_mod.write_text(json.dumps(mod_doc), encoding="utf-8")
            with self.assertRaisesRegex(RuntimeError, "expected only the audited AAR"):
                android_audit.audit_maven(r23_mvn, version="1.0.0")
            mod_doc["variants"][0].pop("capabilities")
            r23_mod.write_text(json.dumps(mod_doc), encoding="utf-8")
            r23_pom = r23_aar.with_suffix(".pom")
            r23_pom.write_text(
                r23_pom.read_text(encoding="utf-8").replace(
                    "</project>",
                    "<repositories><repository><id>evil</id><url>https://evil.invalid</url></repository></repositories></project>",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "dependency-free"):
                android_audit.audit_maven(r23_mvn, version="1.0.0")

            # 26. Round 24 hardening: >4300-digit uses-sdk rejected as RuntimeError (not ValueError),
            #     bounded decompression rejects 50MB BZIP2 dir bomb without OOM, and strict CD/EOCD
            #     tail validation rejects dual-EOCD polyglots / trailing bytes / CD comments.
            huge_sdk_manifest = VALID_AAR_MANIFEST.replace(
                "<uses-feature",
                f'<uses-sdk android:minSdkVersion="{"9" * 5000}"/><uses-feature',
            )
            with self.assertRaisesRegex(
                RuntimeError, "unexpected AAR companion manifest"
            ):
                android_audit.validate_manifest(huge_sdk_manifest.encode("utf-8"))

            import bz2

            bomb_comp = bz2.compress(b"\x00" * (10 * 1024 * 1024))
            bomb_name = b"jni/"
            bomb_lfh = (
                b"PK\x03\x04"
                + struct.pack(
                    "<HHHHHIIIHH",
                    46,
                    0,
                    zipfile.ZIP_BZIP2,
                    0,
                    0,
                    0,
                    len(bomb_comp),
                    0,
                    len(bomb_name),
                    0,
                )
                + bomb_name
                + bomb_comp
            )
            bomb_cd = (
                b"PK\x01\x02"
                + struct.pack(
                    "<HHHHHHIIIHHHHHII",
                    46,
                    46,
                    0,
                    zipfile.ZIP_BZIP2,
                    0,
                    0,
                    0,
                    len(bomb_comp),
                    0,
                    len(bomb_name),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                )
                + bomb_name
            )
            bomb_eocd = b"PK\x05\x06" + struct.pack(
                "<HHHHIIH", 0, 0, 1, 1, len(bomb_cd), len(bomb_lfh), 0
            )
            with (
                zipfile.ZipFile(io.BytesIO(bomb_lfh + bomb_cd + bomb_eocd)) as zf,
                self.assertRaisesRegex(RuntimeError, "non-empty directory|corrupt"),
            ):
                android_audit.validate_aar_payload(zf)

            # Trailing bytes / EOCD comment mismatch (dual-EOCD polyglot vector) rejected.
            trailing_aar = good_raw + b"TRAILING_POLYGLOT"
            with (
                zipfile.ZipFile(io.BytesIO(trailing_aar)) as zf,
                self.assertRaisesRegex(RuntimeError, "EOCD layout or trailing data"),
            ):
                android_audit.validate_aar_payload(zf)


if __name__ == "__main__":
    unittest.main()
