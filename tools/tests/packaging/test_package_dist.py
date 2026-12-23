"""Unit tests for the `dist/` package builder (no pnpm, no network, no real tarball source)."""

from __future__ import annotations

import contextlib
import io
import json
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
        rendered = package_dist.render_release_swiftpm_manifest(
            manifest,
            binary_target="BlengFfiNative",
            url="https://example.invalid/BlengFfiNative-0.0.1.xcframework.zip",
            checksum="abc123",
        )
        self.assertNotIn('path: "apple/BlengFfiNative.xcframework"', rendered)
        self.assertIn(
            'url: "https://example.invalid/BlengFfiNative-0.0.1.xcframework.zip",',
            rendered,
        )
        self.assertIn('checksum: "abc123"', rendered)
        with self.assertRaises(package_dist.PackageError):
            package_dist.render_release_swiftpm_manifest(
                rendered,
                binary_target="BlengFfiNative",
                url="https://example.invalid/other.zip",
                checksum="def456",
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

        (repo / "dev/blengine/bleng/0.0.0/bleng-0.0.0.aar").write_bytes(b"rebuilt")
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


if __name__ == "__main__":
    unittest.main()
