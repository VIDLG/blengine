"""The Android owner-bootstrap patch: four files, required anchors, idempotent."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from tools.tauri_mobile import android_owner_bootstrap as patch

ROOT_BUILD = """buildscript {
    repositories {
        google()
        mavenCentral()
    }
}

allprojects {
    repositories {
        google()
        mavenCentral()
    }
}
"""

APP_BUILD = """android {
    namespace = "dev.blengine.workbench"
    defaultConfig {
        applicationId = "dev.blengine.workbench"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
}
"""

MANIFEST = """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <uses-permission android:name="android.permission.INTERNET" />

    <application android:label="@string/app_name">
    </application>
</manifest>
"""

ACTIVITY = """package dev.blengine.workbench

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }
}
"""

MAVEN = Path("/repo/.work/staged/android-maven")
SOURCES = Path("/repo/tests/consumers/tauri-bleng/android/src/main/kotlin")


def texts() -> dict[str, str]:
    return {
        "root_build": ROOT_BUILD,
        "app_build": APP_BUILD,
        "manifest": MANIFEST,
        "activity": ACTIVITY,
    }


class AndroidOwnerBootstrapTests(unittest.TestCase):
    def apply(self, **overrides: str) -> tuple[str, str, str, str]:
        supplies = texts() | overrides
        return patch.apply(maven_dir=MAVEN, source_dir=SOURCES, **supplies)

    def test_apply_adds_every_part(self) -> None:
        root_build, app_build, manifest, activity = self.apply()
        self.assertEqual(
            patch.missing(
                root_build=root_build,
                app_build=app_build,
                manifest=manifest,
                activity=activity,
                maven_dir=MAVEN,
                source_dir=SOURCES,
            ),
            [],
        )
        self.assertIn(f'maven {{ url = uri("file://{MAVEN}") }}', root_build)
        self.assertIn('implementation("dev.blengine:blehub-android:0.0.1")', app_build)
        self.assertIn('sourceSets.getByName("main").java.srcDir', app_build)
        self.assertIn('excludes += "**/libblehub_uniffi.so"', app_build)
        self.assertIn("JavaVersion.VERSION_17", app_build)
        self.assertIn("JvmTarget.JVM_17", app_build)
        self.assertNotIn("VERSION_1_8", app_build)
        self.assertIn("android.permission.BLUETOOTH_SCAN", manifest)
        self.assertIn('android:usesPermissionFlags="neverForLocation"', manifest)
        self.assertIn("android.permission.BLUETOOTH_CONNECT", manifest)
        self.assertIn("android.permission.ACCESS_FINE_LOCATION", manifest)
        self.assertIn("BlengBootstrap.install(this)", activity)
        self.assertIn("BlengBootstrap.onRequestPermissionsResult", activity)
        self.assertIn("override fun onRequestPermissionsResult", activity)

    def test_apply_is_idempotent(self) -> None:
        patched = self.apply()
        texts_now = dict(
            zip(("root_build", "app_build", "manifest", "activity"), patched)
        )
        self.assertEqual(
            patch.apply(maven_dir=MAVEN, source_dir=SOURCES, **texts_now), patched
        )

    def test_missing_anchors_fail_instead_of_half_patching(self) -> None:
        for override in (
            {"root_build": "allprojects {}\n"},
            {"app_build": APP_BUILD.replace("dependencies {\n", "")},
            {"app_build": APP_BUILD.replace("android {\n", "")},
            {"app_build": APP_BUILD.replace("JvmTarget.JVM_1_8", "JvmTarget.JVM_11")},
            {"manifest": MANIFEST.replace("INTERNET", "INTERNET_X")},
            {
                "activity": ACTIVITY.replace(
                    "    super.onCreate", "    // super.onCreate"
                )
            },
            {
                "activity": ACTIVITY.replace(
                    "  override fun onCreate(savedInstanceState: Bundle?) {\n",
                    "  // no onCreate\n",
                )
            },
        ):
            with (
                self.subTest(override=list(override)),
                self.assertRaises(patch.PatchError),
            ):
                self.apply(**override)

    def test_a_retired_artifact_coordinate_is_rewritten(self) -> None:
        # The artifact's group was renamed once (`dev.blehub` → `dev.blengine`). A generated
        # project patched before the rename still names the retired coordinate; re-running the
        # patch must replace it instead of appending a second implementation line, or Gradle
        # fails to resolve the retired artifact.
        retired = APP_BUILD.replace(
            "dependencies {\n",
            'dependencies {\n    implementation("dev.blehub:blehub-android:0.0.0")\n',
        )
        self.assertIn(
            "dependency",
            patch.missing(
                maven_dir=MAVEN,
                source_dir=SOURCES,
                **(texts() | {"app_build": retired}),
            ),
        )
        _, app_build, _, _ = self.apply(app_build=retired)
        self.assertIn('implementation("dev.blengine:blehub-android:0.0.1")', app_build)
        self.assertNotIn("dev.blehub", app_build)
        self.assertEqual(app_build.count(":blehub-android"), 1)

    def test_a_stale_source_dir_is_detected_and_rewritten(self) -> None:
        # The patch writes an absolute path; a moved checkout leaves the old one behind.
        moved = APP_BUILD.replace(
            "android {\n",
            "android {\n"
            '    sourceSets.getByName("main").java.srcDir("/old/checkout/android/src/main/kotlin")\n',
        )
        self.assertIn(
            "kotlin-source",
            patch.missing(
                maven_dir=MAVEN,
                source_dir=SOURCES,
                **(texts() | {"app_build": moved}),
            ),
        )
        _, app_build, _, _ = self.apply(app_build=moved)
        self.assertIn(f'java.srcDir("{SOURCES}")', app_build)
        self.assertNotIn("/old/checkout", app_build)
        self.assertEqual(app_build.count("java.srcDir"), 1)

    def test_activity_path_follows_the_configured_identifier(self) -> None:
        # `cargo tauri android init` lays MainActivity out under the app identifier's path, so a
        # renamed identity moves the file; deriving it keeps this patch from hardcoding a package.
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            conf = repo / patch.TAURI_CONF
            conf.parent.mkdir(parents=True)
            conf.write_text(
                '{"identifier": "dev.blengine.workbench"}\n', encoding="utf-8"
            )
            root = repo / "gen/android"
            self.assertEqual(
                patch.activity_path(root, repo),
                root / "app/src/main/java/dev/blengine/workbench/MainActivity.kt",
            )

    def test_check_reports_each_missing_part(self) -> None:
        self.assertEqual(
            patch.missing(maven_dir=MAVEN, source_dir=SOURCES, **texts()),
            [
                "dependency",
                "packaging",
                "kotlin-source",
                "java-17",
                "repository",
                "permissions",
                "activity-call",
                "permission-callback",
            ],
        )


if __name__ == "__main__":
    unittest.main()
