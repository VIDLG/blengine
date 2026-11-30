"""Wire the Android owner bootstrap into a Tauri Android project created by `android init`.

`tests/consumers/tauri-bleng/gen/android` is generated and git-ignored, and `init` overwrites it, so the
platform wiring is a **re-runnable patch** rather than a committed edit. The Kotlin bootstrap
itself is tracked (`tests/consumers/tauri-bleng/android/src/main/kotlin`) and only referenced from here.

Four edits, each with a required, named anchor:

1. `build.gradle.kts` — add the repository that carries the staged BleHub artifacts
   (`dev.blengine:blehub-android` / `blehub-uniffi`).
2. `app/build.gradle.kts` — depend on that backend, compile the tracked Kotlin source directory,
   exclude the AAR's own `libblehub_uniffi.so` (this app ships **one** Rust image), and raise the
   Java/Kotlin target to 17 because the published backend is compiled for 17.
3. `AndroidManifest.xml` — the Bluetooth permissions the backend needs on API 31+ and the legacy
   ones below it.
4. `MainActivity.kt` — call `BlengBootstrap.install(this)` after `super.onCreate`, i.e. once the
   Tauri app (and its Rust `AppHandle`) exists.

Every anchor is required: a Tauri template change fails here instead of producing an app that only
looks wired. `--check` reports without writing.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

MAVEN_DIR = Path(".work/staged/android-maven")
KOTLIN_DIR = "tests/consumers/tauri-bleng/android/src/main/kotlin"
TAURI_CONF = Path("tests/consumers/tauri-bleng/tauri.conf.json")
ARTIFACT = "dev.blengine:blehub-android:0.0.1"


def activity_path(root: Path, repo: Path) -> Path:
    """The generated `MainActivity.kt`, whose package is the configured app identifier.

    `cargo tauri android init` lays the activity out under the identifier's path, so a rename
    of the app identity (e.g. `dev.bleng.workbench` → `dev.blengine.workbench`) moves the file.
    Deriving it keeps this patch working across that rename instead of hardcoding a package.
    """
    identifier = json.loads((repo / TAURI_CONF).read_text(encoding="utf-8"))[
        "identifier"
    ]
    return root / "app/src/main/java" / Path(*identifier.split(".")) / "MainActivity.kt"


ALLPROJECTS_ANCHOR = (
    "allprojects {\n    repositories {\n        google()\n        mavenCentral()\n"
)
DEPENDENCIES_ANCHOR = "dependencies {\n"
# The one `blehub-android` implementation line, whatever group/version it currently names. The
# artifact's group changed once already (`dev.blehub` → `dev.blengine`), so a presence check on
# the current coordinate is not enough: a re-run must rewrite the retired line, never append a
# second one (Gradle would then resolve the retired coordinate and fail).
_DEPENDENCY = re.compile(
    r'^    implementation\("[^"]*:blehub-android(?::[^"]*)?"\)\n', re.MULTILINE
)
ANDROID_ANCHOR = "android {\n"
JAVA_SOURCE_ANCHOR = "        sourceCompatibility = JavaVersion.VERSION_1_8\n"
JAVA_TARGET_ANCHOR = "        targetCompatibility = JavaVersion.VERSION_1_8\n"
KOTLIN_TARGET_ANCHOR = "        jvmTarget = JvmTarget.JVM_1_8\n"
INTERNET_ANCHOR = '    <uses-permission android:name="android.permission.INTERNET" />\n'
ACTIVITY_ANCHOR = "    super.onCreate(savedInstanceState)\n"
ONCREATE_ANCHOR = "  override fun onCreate(savedInstanceState: Bundle?) {\n"

PERMISSION_CALLBACK = (
    "  override fun onRequestPermissionsResult(\n"
    "    requestCode: Int,\n"
    "    permissions: Array<out String>,\n"
    "    grantResults: IntArray,\n"
    "  ) {\n"
    "    super.onRequestPermissionsResult(requestCode, permissions, grantResults)\n"
    "    BlengBootstrap.onRequestPermissionsResult(requestCode, grantResults)\n"
    "  }\n\n"
)

PACKAGING_BLOCK = (
    "    packaging {\n"
    "        jniLibs {\n"
    "            // The AAR ships its own Rust image; this app ships one (libbleng_tauri_lib.so).\n"
    '            excludes += "**/libblehub_uniffi.so"\n'
    "        }\n"
    "    }\n"
)

BLUETOOTH_PERMISSIONS = """    <uses-permission
        android:name="android.permission.BLUETOOTH"
        android:maxSdkVersion="30" />
    <uses-permission
        android:name="android.permission.BLUETOOTH_ADMIN"
        android:maxSdkVersion="30" />
    <uses-permission
        android:name="android.permission.ACCESS_FINE_LOCATION"
        android:maxSdkVersion="30" />
    <!-- Without `neverForLocation`, Android 12+ filters scan results unless the app holds
         location access and location services are on. This App does not derive location. -->
    <uses-permission
        android:name="android.permission.BLUETOOTH_SCAN"
        android:usesPermissionFlags="neverForLocation" />
    <uses-permission android:name="android.permission.BLUETOOTH_CONNECT" />
"""


class PatchError(RuntimeError):
    """The generated project does not have the shape this patch knows how to change."""


def missing(
    *,
    root_build: str,
    app_build: str,
    manifest: str,
    activity: str,
    maven_dir: Path,
    source_dir: Path,
) -> list[str]:
    """Which parts of the patch are absent (empty means fully applied)."""
    absent: list[str] = []
    if ARTIFACT not in app_build or any(
        match.group(0).strip() != f'implementation("{ARTIFACT}")'
        for match in _DEPENDENCY.finditer(app_build)
    ):
        absent.append("dependency")
    if "libblehub_uniffi.so" not in app_build:
        absent.append("packaging")
    # The exact path matters: a moved checkout leaves the block in place with a stale
    # `srcDir("…")`, which a presence-only test would call applied.
    if f'java.srcDir("{source_dir}")' not in app_build:
        absent.append("kotlin-source")
    if "JvmTarget.JVM_17" not in app_build:
        absent.append("java-17")
    if str(maven_dir) not in root_build:
        absent.append("repository")
    if 'usesPermissionFlags="neverForLocation"' not in manifest:
        absent.append("permissions")
    if "BlengBootstrap.install(this)" not in activity:
        absent.append("activity-call")
    if "BlengBootstrap.onRequestPermissionsResult" not in activity:
        absent.append("permission-callback")
    return absent


def apply(
    *,
    root_build: str,
    app_build: str,
    manifest: str,
    activity: str,
    maven_dir: Path,
    source_dir: Path,
) -> tuple[str, str, str, str]:
    """Return the four patched files; idempotent, and anchor-checked."""
    absent = missing(
        root_build=root_build,
        app_build=app_build,
        manifest=manifest,
        activity=activity,
        maven_dir=maven_dir,
        source_dir=source_dir,
    )
    if not absent:
        return root_build, app_build, manifest, activity

    if "repository" in absent:
        if ALLPROJECTS_ANCHOR not in root_build:
            raise PatchError(
                "the generated project no longer declares `allprojects { repositories { … } }`"
            )
        root_build = root_build.replace(
            ALLPROJECTS_ANCHOR,
            ALLPROJECTS_ANCHOR
            + f'        maven {{ url = uri("file://{maven_dir}") }}\n',
            1,
        )

    if "dependency" in absent:
        if DEPENDENCIES_ANCHOR not in app_build:
            raise PatchError(
                "the generated app module no longer has a `dependencies {` block"
            )
        # Drop every implementation of this artifact, retired coordinates included, then add
        # the current one: one line either way, whether the project was unpatched, patched
        # before a rename, or patched twice.
        app_build = _DEPENDENCY.sub("", app_build)
        app_build = app_build.replace(
            DEPENDENCIES_ANCHOR,
            DEPENDENCIES_ANCHOR + f'    implementation("{ARTIFACT}")\n',
            1,
        )

    block = ""
    if "kotlin-source" in absent:
        line = f'    sourceSets.getByName("main").java.srcDir("{source_dir}")\n'
        stale = re.search(
            r'^    sourceSets\.getByName\("main"\)\.java\.srcDir\("[^"]*"\)\n',
            app_build,
            re.MULTILINE,
        )
        if stale is not None:
            # A moved checkout leaves the block behind with an old path; rewrite in place
            # instead of appending a second source set.
            app_build = app_build[: stale.start()] + line + app_build[stale.end() :]
        else:
            block += line
    if "packaging" in absent:
        block += PACKAGING_BLOCK
    if block:
        if ANDROID_ANCHOR not in app_build:
            raise PatchError(
                "the generated app module no longer has an `android {` block"
            )
        app_build = app_build.replace(ANDROID_ANCHOR, ANDROID_ANCHOR + block, 1)

    if "java-17" in absent:
        for anchor, replacement in (
            (
                JAVA_SOURCE_ANCHOR,
                "        sourceCompatibility = JavaVersion.VERSION_17\n",
            ),
            (
                JAVA_TARGET_ANCHOR,
                "        targetCompatibility = JavaVersion.VERSION_17\n",
            ),
            (KOTLIN_TARGET_ANCHOR, "        jvmTarget = JvmTarget.JVM_17\n"),
        ):
            if anchor not in app_build:
                raise PatchError(
                    f"the generated app module no longer has {anchor.strip()!r}"
                )
            app_build = app_build.replace(anchor, replacement, 1)

    if "permissions" in absent:
        if INTERNET_ANCHOR not in manifest:
            raise PatchError("the generated manifest no longer declares INTERNET")
        manifest = manifest.replace(
            INTERNET_ANCHOR, INTERNET_ANCHOR + BLUETOOTH_PERMISSIONS, 1
        )

    if "activity-call" in absent:
        if ACTIVITY_ANCHOR not in activity:
            raise PatchError(
                "the generated MainActivity no longer calls super.onCreate"
            )
        activity = activity.replace(
            ACTIVITY_ANCHOR, ACTIVITY_ANCHOR + "    BlengBootstrap.install(this)\n", 1
        )

    if "permission-callback" in absent:
        if ONCREATE_ANCHOR not in activity:
            raise PatchError("the generated MainActivity no longer overrides onCreate")
        activity = activity.replace(
            ONCREATE_ANCHOR, PERMISSION_CALLBACK + ONCREATE_ANCHOR, 1
        )

    return root_build, app_build, manifest, activity


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path("tests/consumers/tauri-bleng/gen/android"),
        help="the project produced by `cargo tauri android init`",
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path("."),
        help="repository root (the patch refers to the staged artifacts and tracked Kotlin)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="report what is missing instead of writing the patch",
    )
    args = parser.parse_args(argv)

    repo = args.repo_root.resolve()
    maven_dir = repo / MAVEN_DIR
    source_dir = repo / KOTLIN_DIR
    if not source_dir.is_dir():
        print(f"android_owner_bootstrap: {source_dir} does not exist", file=sys.stderr)
        return 1

    paths = [
        ("root_build", args.root / "build.gradle.kts"),
        ("app_build", args.root / "app/build.gradle.kts"),
        ("manifest", args.root / "app/src/main/AndroidManifest.xml"),
        ("activity", activity_path(args.root, repo)),
    ]
    try:
        texts = {name: path.read_text(encoding="utf-8") for name, path in paths}
    except OSError as error:
        print(
            f"android_owner_bootstrap: cannot read the project: {error}",
            file=sys.stderr,
        )
        return 1

    absent = missing(maven_dir=maven_dir, source_dir=source_dir, **texts)
    if args.check:
        if absent:
            print(
                f"android_owner_bootstrap=missing parts={','.join(absent)}",
                file=sys.stderr,
            )
            return 1
        print("android_owner_bootstrap=applied")
        return 0
    try:
        patched = apply(maven_dir=maven_dir, source_dir=source_dir, **texts)
    except PatchError as error:
        print(f"android_owner_bootstrap: {error}", file=sys.stderr)
        return 1
    for (name, path), text in zip(paths, patched):
        if text != texts[name]:
            path.write_text(text, encoding="utf-8", newline="\n")
    print(
        f"android_owner_bootstrap=applied parts={','.join(absent) if absent else 'none'}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
