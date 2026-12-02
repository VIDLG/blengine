"""One version, one license, everywhere they are declared.

The shipped version is written in more places than anyone remembers: three npm `package.json`s,
three Gradle publications, two podspec templates (one of them inline in a staging tool), the Maven
artifact path the Android packager asserts, the artifact-only consumer's pinned `file:` paths, and
the three standalone Cargo manifests (the Tauri plugin and the two apps).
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

PROJECT_ROOT = Path(__file__).resolve().parents[1]

NPM_MANIFESTS = (
    "crates/bleng-protocol/ts/package.json",
    "integrations/react-native-bleng/package.json",
    "integrations/tauri-plugin-bleng/guest-js/package.json",
)
GRADLE_PUBLICATIONS = (
    "tests/ffi/runtime/android/bindings/build.gradle.kts",
    "tests/ffi/runtime/android-bleng/bindings/build.gradle.kts",
)
PODSPECS = (
    "platforms/apple/packaging/BleHubApple.podspec",
    "integrations/react-native-bleng/BlengReactNative.podspec",
    "tools/react_native/stage_bleng_apple.py",
)
# The standalone workspaces (the Tauri plugin and the two apps) are not members of the root
# workspace, so the root `[workspace.package]` does not reach them: each declares its own package
# fields, and those literals are the declaration sites this test guards.
CARGO_MANIFESTS = (
    "integrations/tauri-plugin-bleng/Cargo.toml",
    "examples/tauri-quickstart/Cargo.toml",
    "tests/consumers/tauri-bleng/Cargo.toml",
)
# The RN podspec deliberately reads its version from the package manifest (`package["version"]`);
# the other two are templates that must carry the number literally.
DELEGATING_PODSPECS = ("integrations/react-native-bleng/BlengReactNative.podspec",)
# `dev/blengine/bleng/<version>/bleng-<version>.aar`
MAVEN_ARTIFACT = "tools/package_bleng_android.py"
CONSUMER = "tests/consumers/packaged"
CONSUMER_OVERRIDES = "tests/consumers/packaged/pnpm-workspace.yaml"

GRADLE_VERSION = re.compile(r'^\s*version = "([^"]+)"$', re.MULTILINE)
PODSPEC_VERSION = re.compile(r'spec\.version\s*=\s*"([^"]+)"')
PODSPEC_LICENSE = re.compile(r'spec\.license\s*=\s*\{\s*:type\s*=>\s*"([^"]+)"')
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

    def test_every_standalone_cargo_manifest_matches(self) -> None:
        for relative in CARGO_MANIFESTS:
            with self.subTest(manifest=relative):
                self.assertEqual(cargo_package(relative)["version"], version())

    def test_every_gradle_publication_matches(self) -> None:
        for relative in GRADLE_PUBLICATIONS:
            with self.subTest(build=relative):
                text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                declared = GRADLE_VERSION.findall(text)
                self.assertEqual(
                    len(declared), 1, f"expected one publication version in {relative}"
                )
                self.assertEqual(declared[0], version())

    def test_every_literal_podspec_matches(self) -> None:
        for relative in PODSPECS:
            if relative in DELEGATING_PODSPECS:
                continue
            with self.subTest(podspec=relative):
                declared = set(
                    PODSPEC_VERSION.findall(
                        (PROJECT_ROOT / relative).read_text("utf-8")
                    )
                )
                self.assertEqual(declared, {version()})

    def test_the_rn_podspec_delegates_to_its_manifest(self) -> None:
        for relative in DELEGATING_PODSPECS:
            with self.subTest(podspec=relative):
                text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                self.assertIn('spec.version      = package["version"]', text)

    def test_the_maven_artifact_path_matches(self) -> None:
        text = (PROJECT_ROOT / MAVEN_ARTIFACT).read_text(encoding="utf-8")
        self.assertIn(f"dev/blengine/bleng/{version()}/bleng-{version()}.aar", text)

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

    def test_every_podspec_declares_it(self) -> None:
        for relative in PODSPECS:
            with self.subTest(podspec=relative):
                text = (PROJECT_ROOT / relative).read_text(encoding="utf-8")
                declared = set(PODSPEC_LICENSE.findall(text))
                self.assertEqual(declared, {"MIT"})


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
