"""Protect Android BLEngine AAR build recipes and confirm standalone native consumer retirement."""

from __future__ import annotations

import shlex
import subprocess
import unittest
from pathlib import Path

from tools.packaging import android_aar as bleng_package

ROOT = Path(__file__).resolve().parents[3]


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
    def test_standalone_native_android_consumer_is_retired(self) -> None:
        self.assertFalse((ROOT / "tests/consumers/android").exists())
        self.assertFalse((ROOT / "tests/consumers/apple").exists())
        self.assertEqual(
            bleng_package.PACKAGING_PROJECT, ROOT / "crates/bleng-ffi/android"
        )
        self.assertEqual(
            bleng_package.MAVEN_ROOT, ROOT / ".work/staged/android-bleng-maven"
        )
        command = bleng_package.gradle(
            bleng_package.PACKAGING_PROJECT, ":bindings:assembleRelease"
        )
        self.assertEqual(
            Path(command[command.index("-p") + 1]),
            ROOT / "crates/bleng-ffi/android",
        )
        self.assertEqual(
            Path(command[command.index("--project-cache-dir") + 1]),
            ROOT / ".work/android-bleng/packaging/project-cache",
        )

    def test_clean_candidate_is_explicit_scoped_and_finishes_with_the_package_build(
        self,
    ) -> None:
        commands = expand("android-candidate-build")
        self.assertEqual(len(commands), 3)
        self.assertEqual(
            commands[0][commands[0].index("-p") + 1],
            "crates/bleng-ffi/android",
        )
        self.assertIn(":bindings:clean", commands[0])
        self.assertEqual(
            commands[1],
            [
                "rm",
                "-rf",
                ".work/android-bleng/generated",
            ],
        )
        self.assertEqual(
            commands[2],
            ["just", "ffi::android-bleng-build"],
        )
        self.assertFalse(
            any(
                "tools.platform.android.run_instrumentation" in command
                for command in commands
            )
        )


if __name__ == "__main__":
    unittest.main()
