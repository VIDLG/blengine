"""Package-line boundaries: the shipped native image is BLEngine (`crates/bleng-ffi`).

`crates/blehub-uniffi` has been retired and folded into `crates/bleng-ffi` (exporting strictly
`bleng_core` and `bleng_ffi`). The release path includes npm, Flutter, the Android AAR and the
Apple package. This guard keeps retired package names out of the release inputs.
"""

from __future__ import annotations

import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[3]

#: The inputs that decide what `just package::*` exports.
RELEASE_PATH = (
    ROOT / "tools" / "packaging" / "dist.py",
    ROOT / "tools" / "packaging" / "desktop_cli.py",
    ROOT / "tools" / "packaging" / "release_assets.py",
    ROOT / "tools" / "tests" / "packaging" / "test_dist_consumer.py",
    ROOT / "tools" / "packaging" / "android_aar.py",
    ROOT / "tools" / "packaging" / "apple_uniffi.py",
    ROOT / "just" / "package" / "mod.just",
    ROOT / ".github" / "workflows" / "packages.yml",
    ROOT / ".github" / "workflows" / "release.yml",
    ROOT / ".github" / "workflows" / "ci.yml",
)

#: Previously retired image and package names.
FIXTURE_MARKERS = (
    "blehub-uniffi",
    "blehub_uniffi",
    "blehub-android",
    "blehub-apple",
    "bleng-protocol",
    "bleng_protocol",
    "BleHubUniFfi",
    "BleHubApple",
)

#: The shipped image must be named somewhere in the release path, so the test cannot pass by
#: scanning the wrong (or empty) set of files.
PRODUCT_MARKER = "bleng-ffi"


class PackageBoundaryTests(unittest.TestCase):
    def test_release_path_excludes_retired_packages(self) -> None:
        for path in RELEASE_PATH:
            text = path.read_text(encoding="utf-8")
            for marker in FIXTURE_MARKERS:
                self.assertNotIn(
                    marker,
                    text,
                    f"{path.relative_to(ROOT)} must not reference the {marker} fixture",
                )

    def test_shared_aar_is_java_only_and_is_the_only_image_dependency(self) -> None:
        packaging = ROOT / "crates/bleng-ffi/android"
        publication = (packaging / "bindings/build.gradle.kts").read_text(
            encoding="utf-8"
        )
        self.assertIn('java.srcDir("../../../../backends/android/java")', publication)
        self.assertIn('java.srcDir("../../java")', publication)
        self.assertIn(
            'jniLibs.srcDir("../../../../.work/android-bleng/generated/jni")',
            publication,
        )
        self.assertIn('consumerProguardFiles("consumer-rules.pro")', publication)
        self.assertNotIn(
            "org.jetbrains.kotlin",
            (packaging / "build.gradle.kts").read_text(encoding="utf-8"),
        )
        for token in (
            "org.jetbrains.kotlin",
            "generated/kotlin",
            "net.java.dev.jna",
            "kotlinx-coroutines",
            "implementation(",
            "api(",
        ):
            self.assertNotIn(token, publication)
        for integration in ("react-native-bleng", "flutter-bleng"):
            with self.subTest(integration=integration):
                build = (
                    ROOT / "integrations" / integration / "android/build.gradle"
                ).read_text(encoding="utf-8")
                self.assertIn(
                    'implementation "dev.blengine:bleng:$blengVersion"', build
                )
                for token in (
                    "generated/kotlin",
                    "net.java.dev.jna",
                    "kotlinx-coroutines",
                    "jniLibs.srcDir",
                ):
                    self.assertNotIn(token, build)

    def test_apple_ci_and_release_use_audited_recipes(self) -> None:
        for workflow, job in (("ci", "apple-and-web"), ("release", "build-apple")):
            with self.subTest(workflow=workflow):
                path = ROOT / ".github" / "workflows" / f"{workflow}.yml"
                text = path.read_text(encoding="utf-8")
                steps = yaml.safe_load(text)["jobs"][job]["steps"]
                setup = next(
                    step
                    for step in steps
                    if step.get("uses", "").startswith("prefix-dev/setup-pixi@")
                )
                self.assertIn("apple-ci", setup["with"]["environments"].split())
                stage = next(
                    step
                    for step in steps
                    if "ffi::apple-bleng-package" in step.get("run", "")
                )
                self.assertEqual(stage["env"]["BLENG_DIST"], "dist-apple")
                commands = [
                    line.strip()
                    for line in stage["run"].splitlines()
                    if line.strip().startswith("pixi run")
                ]
                self.assertEqual(
                    commands,
                    [
                        "pixi run -e apple-ci just ffi::apple-bleng-package",
                        "pixi run -e apple-ci just package::apple",
                        "pixi run -e apple-ci just package::verify",
                        "pixi run -e apple-ci just package::apple-smoke",
                    ],
                )
                self.assertNotIn("tools.packaging.apple_uniffi", text)
                self.assertNotIn("--bleng", text)

    def test_release_publishes_the_cli_exercised_on_apple_silicon(self) -> None:
        path = ROOT / ".github/workflows/release.yml"
        jobs = yaml.safe_load(path.read_text("utf-8"))["jobs"]
        apple = jobs["build-apple"]
        cli = next(step for step in apple["steps"] if step.get("id") == "cli")
        self.assertEqual(cli["env"]["BLENG_DIST"], "dist-apple")
        commands = cli["run"]
        build = commands.index("just desktop::cli-release")
        test = commands.index(
            "cargo test --locked --release -p bleng-desktop-cli --features apple-backend --test cli_mcp"
        )
        pin = commands.index(
            'cp .work/cargo-target/release/bleng-desktop "${BLENG_TEST_CLI}"'
        )
        self.assertLess(build, pin)
        self.assertLess(pin, test)
        self.assertLess(
            test, commands.index('just package::desktop-cli "${BLENG_TEST_CLI}"')
        )
        self.assertNotIn("lab", commands)
        self.assertIn("steps.cli.outputs.sha256", apple["outputs"]["cli_sha256"])
        steps = jobs["publish"]["steps"]
        verify = next(step for step in steps if "CLI_SHA256" in step.get("env", {}))
        self.assertIn(
            "needs.build-apple.outputs.cli_sha256", verify["env"]["CLI_SHA256"]
        )
        self.assertIn("tools.packaging.dist verify dist --complete", verify["run"])
        self.assertIn("${CLI_SHA256}", verify["run"])
        self.assertIn("sha256sum -c -", verify["run"])
        publish = next(
            step for step in steps if "action-gh-release" in step.get("uses", "")
        )
        self.assertLess(steps.index(verify), steps.index(publish))
        self.assertTrue(publish["with"]["fail_on_unmatched_files"])
        self.assertIn(
            "/bleng-desktop-${{ needs.validate.outputs.version }}-macos-arm64.tar.gz",
            publish["with"]["files"],
        )

    def test_release_path_names_the_shipped_image(self) -> None:
        combined = "\n".join(path.read_text(encoding="utf-8") for path in RELEASE_PATH)
        self.assertIn(
            PRODUCT_MARKER,
            combined,
            "the release path must build the shipped bleng-ffi image",
        )


if __name__ == "__main__":
    unittest.main()
