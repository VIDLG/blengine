"""One version, one license, everywhere they are declared.

The shipped version is written in more places than anyone remembers: four npm `package.json`s,
the Flutter `pubspec.yaml`, Gradle publications, the Maven artifact path the Android packager
asserts, the artifact-only consumer's pinned `file:` paths, and the three standalone Cargo
manifests (the Tauri plugin and the two apps).
A bump that misses one of them either publishes two versions under one name or leaves the consumer
pointing at a tarball nobody will build.

`VERSION` at the repository root is the source of truth; this test fails when any declaration
disagrees with it, so the drift is caught before a pack. License drift is guarded the same way: the
repository is MIT, so every published manifest must say MIT.

Run with `just package::test` (offline; no build, no network).
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path

# Stdlib on the interpreter the tools run on (pixi: Python >= 3.12). Ruff's default target
# predates `tomllib`, so it sorts it with the third-party block; this note is why.
import tomllib

from tools.packaging import android_aar
from tools.packaging.bump_version import check_version_sync

PROJECT_ROOT = Path(__file__).resolve().parents[3]

NPM_MANIFESTS = (
    "crates/bleng-core/ts/package.json",
    "crates/bleng-wire/ts/package.json",
    "integrations/react-native-bleng/package.json",
    "integrations/tauri-plugin-bleng/guest-js/package.json",
)
NPM_LOCKFILES = (
    "integrations/react-native-bleng/package-lock.json",
    "tests/consumers/react-native-bleng/package-lock.json",
)
GRADLE_PUBLICATIONS = ("crates/bleng-ffi/android/bindings/build.gradle.kts",)
PUBSPEC_MANIFESTS = ("integrations/flutter-bleng/pubspec.yaml",)
# The standalone workspaces (the Tauri plugin and the two apps) are not members of the root
# workspace, so the root `[workspace.package]` does not reach them: each declares its own package
# fields, and those literals are the declaration sites this test guards.
CARGO_MANIFESTS = (
    "integrations/tauri-plugin-bleng/Cargo.toml",
    "examples/tauri-quickstart/Cargo.toml",
    "tests/consumers/tauri-bleng/Cargo.toml",
)
CONSUMER = "tests/consumers/packaged"
CONSUMER_OVERRIDES = "tests/consumers/packaged/pnpm-workspace.yaml"

FILE_SPEC = re.compile(r"file:(?:[^\"\s]+/)?(\d+\.\d+\.\d+)/[^\"\s]+")


def version() -> str:
    return (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()


def cargo_package(relative: str) -> dict:
    """The `[package]` table of one manifest."""
    text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
    return tomllib.loads(text)["package"]


def shipped_license() -> str:
    """The repository license, read from the LICENSE file's first line."""
    first = (PROJECT_ROOT / "LICENSE").read_text(encoding="utf-8").splitlines()[0]
    if not first.startswith("MIT License"):
        raise AssertionError(f"LICENSE is not MIT: {first!r}")
    return "MIT"


class VersionTests(unittest.TestCase):
    def test_the_version_file_is_semver(self) -> None:
        self.assertRegex(version(), r"^\d+\.\d+\.\d+$")

    def test_every_npm_manifest_matches(self) -> None:
        for relative in NPM_MANIFESTS:
            with self.subTest(manifest=relative):
                declared = json.loads(
                    (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                )
                self.assertEqual(declared["version"], version())

    def test_every_npm_lockfile_matches(self) -> None:
        for relative in NPM_LOCKFILES:
            with self.subTest(lockfile=relative):
                declared = json.loads(
                    (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                )
                self.assertEqual(declared["version"], version())
                packages = declared["packages"]
                self.assertEqual(packages[""]["version"], version())
                for key, meta in packages.items():
                    if str(meta.get("name", "")).startswith("@blengine/"):
                        self.assertEqual(
                            meta["version"], version(), f"{relative}:{key}"
                        )

    def test_every_standalone_cargo_manifest_matches(self) -> None:
        for relative in CARGO_MANIFESTS:
            with self.subTest(manifest=relative):
                self.assertEqual(cargo_package(relative)["version"], version())

    def test_every_gradle_publication_delegates_to_version_file(self) -> None:
        for relative in GRADLE_PUBLICATIONS:
            with self.subTest(build=relative):
                text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                self.assertIn(
                    'version = file("../../../../VERSION").readText().trim()',
                    text,
                    f"expected {relative} to read VERSION dynamically",
                )
        rn_app_gradle = (
            PROJECT_ROOT / "tests/consumers/react-native-bleng/android/app/build.gradle"
        ).read_text(encoding="utf-8")
        self.assertIn(
            'def blengVersion = file("../../../../../VERSION").text.trim()',
            rn_app_gradle,
        )
        self.assertIn(
            'androidTestImplementation("dev.blengine:bleng:${blengVersion}")',
            rn_app_gradle,
        )

    def test_every_pubspec_manifest_matches(self) -> None:
        for relative in PUBSPEC_MANIFESTS:
            with self.subTest(manifest=relative):
                text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                match = re.search(r"^version:\s*([^\s#]+)", text, re.MULTILINE)
                self.assertIsNotNone(match, f"missing version in {relative}")
                assert match is not None
                self.assertEqual(match.group(1), version())

    def test_only_rn_cli_discovery_podspec_stub_remains_in_integrations(self) -> None:
        # Flutter 3.44+ SwiftPM requires zero podspecs; RN 0.89 / cli-config-apple 21.x still checks
        # for a root `*.podspec` marker before delegating to `Package.swift`.
        found = sorted(
            path.relative_to(PROJECT_ROOT).as_posix()
            for path in (PROJECT_ROOT / "integrations").rglob("*.podspec")
            if "node_modules" not in path.parts
        )
        self.assertEqual(
            found, ["integrations/react-native-bleng/BlengReactNative.podspec"]
        )
        stub = (PROJECT_ROOT / found[0]).read_text(encoding="utf-8")
        self.assertIn('spec.version      = package["version"]', stub)
        self.assertIn('spec.license      = { :type => "MIT" }', stub)

    def test_the_maven_artifact_path_matches(self) -> None:
        self.assertEqual(
            android_aar.ARTIFACT_PATH,
            Path(f"dev/blengine/bleng/{version()}/bleng-{version()}.aar"),
        )

    def test_the_artifact_consumer_pins_this_version(self) -> None:
        declared = json.loads(
            (PROJECT_ROOT / CONSUMER / "package.json").read_text(encoding="utf-8")
        )
        local = {
            name: spec
            for name, spec in declared["dependencies"].items()
            if spec.startswith("file:")
        }
        self.assertEqual(len(local), 3)
        for name, spec in local.items():
            with self.subTest(package=name):
                self.assertEqual(FILE_SPEC.findall(spec), [version()])
        overrides = (PROJECT_ROOT / CONSUMER_OVERRIDES).read_text(encoding="utf-8")
        self.assertEqual(FILE_SPEC.findall(overrides), [version()])

    def test_every_owned_manifest_lockfile_and_doc_site_is_in_sync(self) -> None:
        self.assertEqual(
            check_version_sync(root=PROJECT_ROOT),
            [],
            "run `pixi run just package::bump-version <VERSION>` and update CHANGELOG*.md to synchronize drifted files",
        )


class LicenseTests(unittest.TestCase):
    def test_the_repository_is_mit(self) -> None:
        self.assertEqual(shipped_license(), "MIT")

    def test_every_npm_manifest_declares_it(self) -> None:
        for relative in NPM_MANIFESTS:
            with self.subTest(manifest=relative):
                declared = json.loads(
                    (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                )
                self.assertEqual(declared.get("license"), "MIT")

    def test_every_standalone_cargo_manifest_declares_it(self) -> None:
        for relative in CARGO_MANIFESTS:
            with self.subTest(manifest=relative):
                self.assertEqual(
                    cargo_package(relative).get("license"), shipped_license()
                )


class WorkspaceLicenseTests(unittest.TestCase):
    """The library tier declares no Cargo license, on purpose.

    Every crate there is `publish = false` and `LICENSE` governs the repository, so a per-crate
    value (inherited or literal) would be one more declaration site nothing checks. The standalone
    workspaces above are the exception: they ship packages, so their literals are guarded.
    """

    def test_no_workspace_member_declares_a_license(self) -> None:
        root = tomllib.loads((PROJECT_ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertNotIn("license", root["workspace"]["package"])
        for member in root["workspace"]["members"]:
            with self.subTest(member=member):
                self.assertNotIn("license", cargo_package(f"{member}/Cargo.toml"))


if __name__ == "__main__":
    unittest.main()
