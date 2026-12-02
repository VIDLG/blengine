"""Protect incremental/candidate build boundaries without executing Gradle or devices."""

from __future__ import annotations

import re
import shlex
import subprocess
import unittest
from pathlib import Path

from tools import package_bleng_android as bleng_package

ROOT = Path(__file__).resolve().parents[3]


def version() -> str:
    """The declared package version, so a version bump never breaks this boundary test."""
    return (ROOT / "VERSION").read_text(encoding="utf-8").strip()


def expand(recipe: str, *arguments: str) -> list[list[str]]:
    result = subprocess.run(
        ["just", "--dry-run", "ffi", recipe, *arguments],
        cwd=ROOT,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=True,
        timeout=15,
    )
    return [shlex.split(line) for line in result.stdout.splitlines() if line.strip()]


class AndroidBuildRecipeTests(unittest.TestCase):
    def test_android_gate_runs_the_uniffi_runtime_contract_only(self) -> None:
        """The one published-ABI runtime gate left: the canonical UniFFI image.

        The Kotlin backend's own artifact consumer was retired with it, so a `--app-apk` here
        would name a package that no longer exists.
        """
        commands = expand("android", "physical")
        installs = [command for command in commands if "--test-apk" in command]
        self.assertEqual(len(installs), 1)
        command = installs[0]
        self.assertEqual(
            command[command.index("--test-apk") + 1],
            "tests/ffi/runtime/android/bindings/build/outputs/apk/androidTest/debug/"
            "bindings-debug-androidTest.apk",
        )
        self.assertNotIn("--app-apk", command)
        self.assertIn("dev.blehub.ffi.runtime.UniFfiAndroidRuntimeTest", command)

    def test_bleng_consumer_moves_without_moving_packaging_or_output_roots(
        self,
    ) -> None:
        command = bleng_package.gradle(
            bleng_package.CONSUMER_PROJECT,
            ":app:verifyBlengArtifact",
            ":app:assembleDebug",
            ":app:assembleDebugAndroidTest",
        )
        self.assertEqual(
            Path(command[command.index("-p") + 1]),
            ROOT / "tests/consumers/android/bleng",
        )
        self.assertEqual(
            Path(command[command.index("--project-cache-dir") + 1]),
            ROOT / ".work/android-bleng/consumer/project-cache",
        )
        self.assertEqual(
            bleng_package.PACKAGING_PROJECT, ROOT / "tests/ffi/runtime/android-bleng"
        )
        self.assertEqual(
            bleng_package.MAVEN_ROOT, ROOT / ".work/staged/android-bleng-maven"
        )
        self.assertIn(":app:verifyBlengArtifact", command)

    def test_nested_consumer_resolves_only_its_staged_artifact_lane(self) -> None:
        android = ROOT / "tests/consumers/android"
        self.assertFalse((android / "settings.gradle.kts").exists())
        self.assertFalse((ROOT / "tests/consumers/android-bleng").exists())
        # The Kotlin backend and its artifact consumer are retired; `bleng` is the whole lane.
        self.assertEqual(
            sorted(
                path.name
                for path in android.iterdir()
                if path.is_dir() and not path.name.startswith(".")
            ),
            ["bleng"],
        )
        stamped = version()
        lane = android / "bleng"
        cases = (
            ("settings.gradle.kts", ".work/staged/android-bleng-maven"),
            ("build.gradle.kts", ".work/android-bleng/consumer/${project.name}"),
            (
                "app/build.gradle.kts",
                (
                    f".work/staged/android-bleng-maven/dev/blengine/bleng/{stamped}/"
                    f"bleng-{stamped}.aar"
                ),
            ),
        )
        for relative, expected in cases:
            with self.subTest(relative=relative):
                text = (lane / relative).read_text(encoding="utf-8")
                paths = re.findall(r'\bfile\("(\.\./[^"\n]+)"\)', text)
                self.assertEqual(len(paths), 1)
                self.assertEqual((lane / paths[0]).resolve(), ROOT / expected)
        settings = (lane / "settings.gradle.kts").read_text(encoding="utf-8")
        self.assertEqual(
            re.findall(r"^include\((.*)\)$", settings, re.MULTILINE), ['":app"']
        )
        self.assertNotIn("includeBuild", settings)
        app = (lane / "app/build.gradle.kts").read_text(encoding="utf-8")
        self.assertIn(f'implementation("dev.blengine:bleng:{stamped}")', app)
        self.assertNotRegex(app, r"\b(?:project|files)\(")
        self.assertNotIn("sourceSets", app)

    def test_default_runtime_build_is_incremental_and_stamps_only_published_artifacts(
        self,
    ) -> None:
        commands = expand("android", "physical")
        for command in commands:
            self.assertNotIn("--rerun-tasks", command)
            self.assertFalse(any(part.endswith(":clean") for part in command))
            self.assertNotEqual(command[:2], ["rm", "-rf"])
        self.assertEqual(
            sum(
                ":bindings:assembleDebugAndroidTest" in command for command in commands
            ),
            1,
        )

    def test_clean_candidate_is_explicit_scoped_and_finishes_with_the_package_build(
        self,
    ) -> None:
        commands = expand("android-candidate-build")
        self.assertEqual(len(commands), 3)
        self.assertEqual(
            commands[0][commands[0].index("-p") + 1], "tests/ffi/runtime/android"
        )
        self.assertIn(":bindings:clean", commands[0])
        self.assertEqual(
            commands[1],
            [
                "rm",
                "-rf",
                "tests/ffi/generated/android-kotlin",
                "tests/ffi/generated/android-jni",
            ],
        )
        self.assertEqual(
            commands[2],
            ["pixi", "run", "just", "ffi", "android-bleng-build"],
        )
        self.assertFalse(
            any("tools.android.run_instrumentation" in command for command in commands)
        )
