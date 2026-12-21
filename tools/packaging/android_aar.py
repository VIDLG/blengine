"""Build and audit the Java/JNI-only BLEngine Android Maven publication for RN and Flutter."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

from tools.packaging.android_uniffi import DEFAULT_LIBRARY_NAME, TARGETS, _ndk_host_tag
from tools.platform.android.toolchain import toolchain_environment

PROJECT_ROOT = Path(__file__).resolve().parents[2]
WORK_ROOT = PROJECT_ROOT / ".work" / "android-bleng"
TARGET_ROOT = PROJECT_ROOT / ".work" / "cargo-target" / "bleng-ffi-android"
GENERATED_ROOT = WORK_ROOT / "generated"
MAVEN_ROOT = PROJECT_ROOT / ".work" / "staged" / "android-bleng-maven"
BLENG_VERSION = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
ARTIFACT_PATH = Path(f"dev/blengine/bleng/{BLENG_VERSION}/bleng-{BLENG_VERSION}.aar")
BLENG_LIBRARY_NAME = "libbleng_ffi.so"
ELF_MACHINE = {"arm64-v8a": 183, "x86_64": 62}  # EM_AARCH64, EM_X86_64
PACKAGING_PROJECT = PROJECT_ROOT / "crates/bleng-ffi/android"
CONFIG = PROJECT_ROOT / "crates/bleng-ffi/android/uniffi.bleng.android.toml"
MANIFEST = PROJECT_ROOT / "crates/bleng-ffi/Cargo.toml"
FORBIDDEN = (
    "foreignprobe",
    "foreign_probe",
    "asyncprobe",
    "async_spike",
    "ffi_test",
    "test_harness",
    "toy",
)
CENTRAL_METHODS = {
    "owner_id",
    "is_active",
    "active_owner_start",
    "last_close",
    "start",
    "shutdown",
    "shutdown_receipt",
    "begin_observe_adapter",
    "begin_observe_companion_presence",
    "begin_query_devices",
    "begin_adopt_platform",
    "adopt_peripheral",
    "begin_scan",
}
REQUIRED_CLASSES = {
    # The backend crate's Java seams, shipped with the image their native methods live in: the
    # forwarding seam and the platform-bound companion-presence service.
    "dev/blengine/bleng/rust/BlengSeam.class",
    "dev/blengine/bleng/rust/CompanionDeviceService.class",
    # The Android seam's retention entry point, shipped with the image it forwards to.
    "dev/blengine/bleng/rust/CentralLifetime.class",
}
REQUIRED_CONSUMER_RULES = ("-keep class dev.blengine.bleng.rust.** { *; }",)
REQUIRED_JNI_EXPORTS = {
    "Java_dev_blengine_bleng_rust_BlengSeam_initialize",
    "Java_dev_blengine_bleng_rust_BlengSeam_nativeCompanionPresence",
    "Java_dev_blengine_bleng_rust_CentralLifetime_hold",
    "Java_dev_blengine_bleng_rust_CentralLifetime_retire",
}


def run_step(label: str, command: list[str], environment: dict[str, str]) -> None:
    """Keep build output in BLEngine logs, retaining failure status and detail."""
    log = WORK_ROOT / "logs" / f"{label}.log"
    print(f"[android-bleng] {label}; log={log}", flush=True)
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "tools.io.run_quiet",
            *(["--no-tty", "--progress-seconds", "30"] if os.name == "posix" else []),
            str(log),
            "--",
            *command,
        ],
        cwd=PROJECT_ROOT,
        env=environment,
        stdin=subprocess.DEVNULL,
        check=False,
        timeout=1800,
    )
    if result.returncode:
        raise RuntimeError(
            f"{label} failed with exit code {result.returncode}; see {log}"
        )


def validate_bindings(root: Path) -> set[str]:
    """Read the ELF contract from the same Kotlin sources compiled by RN androidTest."""
    expected = {
        Path("dev/bleng_core/bleng_core.kt"),
        Path("dev/bleng_ffi/bleng_ffi.kt"),
    }
    actual = {path.relative_to(root) for path in root.rglob("*.kt")}
    if actual != expected:
        raise RuntimeError(f"unexpected BLEngine Kotlin files: {sorted(actual)}")
    symbols: set[str] = set()
    for relative, package in (
        (Path("dev/bleng_core/bleng_core.kt"), "dev.bleng_core"),
        (Path("dev/bleng_ffi/bleng_ffi.kt"), "dev.bleng_ffi"),
    ):
        text = (root / relative).read_text(encoding="utf-8")
        if not re.search(rf"^package {re.escape(package)}$", text, re.MULTILINE):
            raise RuntimeError(f"wrong Kotlin package in {relative}")
        if any(token in text.lower() for token in FORBIDDEN):
            raise RuntimeError(f"probe/test surface in {relative}")
        symbols.update(re.findall(r"\b(?:external )?fun ((?:uniffi|ffi)_\w+)\(", text))
    central_methods = {
        symbol.removeprefix("uniffi_bleng_ffi_fn_method_central_")
        for symbol in symbols
        if symbol.startswith("uniffi_bleng_ffi_fn_method_central_")
    }
    central_symbols = {
        # The image assembles its owner itself; there is no foreign-session constructor.
        "uniffi_bleng_ffi_fn_constructor_central_native_android",
        "uniffi_bleng_ffi_fn_constructor_central_native_apple",
        "uniffi_bleng_ffi_fn_clone_central",
        "uniffi_bleng_ffi_fn_free_central",
        *(f"uniffi_bleng_ffi_fn_method_central_{method}" for method in CENTRAL_METHODS),
    }
    if central_methods != CENTRAL_METHODS or not central_symbols <= symbols:
        raise RuntimeError(
            "unexpected Central object exports: "
            f"missing={sorted(central_symbols - symbols)}, methods={sorted(central_methods)}"
        )
    return symbols


def validate_symbols(symbols: set[str], expected: set[str]) -> None:
    """Require precisely the generated two-component FFI surface, not just a marker."""
    exports = {symbol for symbol in symbols if symbol.startswith(("uniffi_", "ffi_"))}
    known_components = {"bleng_core", "bleng_ffi"}
    components = {
        component
        for component in known_components
        if any(
            symbol.startswith(f"{prefix}_{component}_")
            for prefix in ("uniffi", "ffi")
            for symbol in exports
        )
    }
    if components != known_components:
        raise RuntimeError(f"unexpected UniFFI components: {sorted(components)}")
    if any(token in symbol.lower() for symbol in symbols for token in FORBIDDEN):
        raise RuntimeError("probe/test export in BLEngine ELF")
    if exports != expected:
        raise RuntimeError(
            f"BLEngine FFI export mismatch: missing={sorted(expected - exports)}, extra={sorted(exports - expected)}"
        )


def validate_manifest(data: bytes) -> None:
    android = "{http://schemas.android.com/apk/res/android}"
    try:
        manifest = ET.fromstring(data)
    except ET.ParseError as error:
        raise RuntimeError("invalid AAR manifest") from error
    feature = manifest.find(
        f"uses-feature[@{android}name='android.software.companion_device_setup']"
    )
    service = manifest.find(
        f"application/service[@{android}name='dev.blengine.bleng.rust.CompanionDeviceService']"
    )
    if (
        feature is None
        or feature.get(android + "required") != "false"
        or service is None
        or service.get(android + "exported") != "true"
        or service.get(android + "permission")
        != "android.permission.BIND_COMPANION_DEVICE_SERVICE"
        or service.find(
            f"intent-filter/action[@{android}name='android.companion.CompanionDeviceService']"
        )
        is None
        or manifest.findall("uses-permission")
    ):
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )


def validate_classes(data: bytes) -> None:
    with zipfile.ZipFile(io.BytesIO(data)) as classes:
        names = [info.filename for info in classes.infolist() if not info.is_dir()]
        missing = REQUIRED_CLASSES - set(names)
        if missing:
            raise RuntimeError(f"AAR lacks required Java seams: {sorted(missing)}")
        if len(names) != len(set(names)):
            raise RuntimeError("duplicate entry in AAR classes.jar")
        for name in names:
            if any(token in name.lower() for token in FORBIDDEN):
                raise RuntimeError(f"probe/test class in BLEngine AAR: {name}")
            # Anonymous callbacks and nested helpers belong to the declaring Java seam.
            if re.sub(r"\$[\w$]+\.class$", ".class", name) not in REQUIRED_CLASSES:
                raise RuntimeError(f"unexpected AAR classes.jar entry: {name}")
            if re.search(
                rb"dev/bleng_(core|ffi)/|com/sun/jna/|kotlin(x)?/", classes.read(name)
            ):
                raise RuntimeError(f"test-only reference in AAR class: {name}")


def validate_aar_payload(
    archive: zipfile.ZipFile, library_name: str = DEFAULT_LIBRARY_NAME
) -> None:
    """Validate the portable AAR contract even on hosts without an Android toolchain."""
    expected_images = {f"jni/{target.abi}/{library_name}" for target in TARGETS}
    names = [info.filename for info in archive.infolist() if not info.is_dir()]
    images = {name for name in names if name.endswith(".so")}
    if images != expected_images or any(names.count(name) != 1 for name in images):
        raise RuntimeError(
            f"AAR must contain one BLEngine Rust image per ABI: {sorted(images)}"
        )
    required = {"AndroidManifest.xml", "classes.jar", "proguard.txt"}
    allowed = (
        required
        | expected_images
        | {
            "R.txt",
            "META-INF/com/android/build/gradle/aar-metadata.properties",
        }
    )
    if len(names) != len(set(names)) or required - set(names) or set(names) - allowed:
        raise RuntimeError(
            f"unexpected AAR entries: missing={sorted(required - set(names))}, "
            f"extra={sorted(set(names) - allowed)}, duplicates={len(names) - len(set(names))}"
        )
    validate_manifest(archive.read("AndroidManifest.xml"))
    validate_classes(archive.read("classes.jar"))
    rules = archive.read("proguard.txt").decode("utf-8").splitlines()
    active = [line.partition("#")[0].strip() for line in rules]
    if tuple(filter(None, active)) != REQUIRED_CONSUMER_RULES:
        raise RuntimeError(f"unexpected AAR consumer rules: {active}")
    for target in TARGETS:
        image = f"jni/{target.abi}/{library_name}"
        data = archive.read(image)
        # llvm-nm can read either architecture even if the ABI directories are swapped.
        if (
            not data.startswith(b"\x7fELF\x02\x01")  # ELF64, little-endian
            or int.from_bytes(data[16:18], "little") != 3  # ET_DYN
            or int.from_bytes(data[18:20], "little") != ELF_MACHINE[target.abi]
        ):
            raise RuntimeError(f"wrong ELF for {target.abi}: {image}")


def audit_aar(
    aar: Path,
    nm: Path,
    expected: set[str],
    *,
    library_name: str = DEFAULT_LIBRARY_NAME,
) -> None:
    """Allow only the Java seams, required Android packaging and one Rust image per ABI."""
    with zipfile.ZipFile(aar) as archive:
        validate_aar_payload(archive, library_name)
        for target in TARGETS:
            image = WORK_ROOT / "audit" / target.abi / library_name
            image.parent.mkdir(parents=True, exist_ok=True)
            data = archive.read(f"jni/{target.abi}/{library_name}")
            image.write_bytes(data)
            result = subprocess.run(
                [
                    str(nm),
                    "--dynamic",
                    "--defined-only",
                    "--extern-only",
                    "--format=just-symbols",
                    str(image),
                ],
                capture_output=True,
                text=True,
                check=True,
                timeout=60,
            )
            symbols = set(result.stdout.split())
            validate_symbols(symbols, expected)
            missing = REQUIRED_JNI_EXPORTS - symbols
            if missing:
                raise RuntimeError(
                    f"{target.abi} missing JNI exports: {sorted(missing)}"
                )
            (image.parent / "exports.txt").write_text(result.stdout, encoding="utf-8")
            print(
                f"bleng_elf_audit_{target.abi}=bleng_core+bleng_ffi single-image",
                flush=True,
            )


def audit_maven(root: Path) -> None:
    """Gradle reads .module in preference to the POM. Both must be dependency-free."""
    aar = root / ARTIFACT_PATH
    pom = aar.with_suffix(".pom")
    module = aar.with_suffix(".module")
    # The distribution copies the entire coordinate directory, including any classifiers.
    published = {aar, pom, module, aar.parent.parent / "maven-metadata.xml"}
    for path in root.rglob("*"):
        if not path.is_file():
            continue
        base = (
            path.with_suffix("")
            if path.suffix in {".md5", ".sha1", ".sha256", ".sha512"}
            else path
        )
        if base not in published:
            raise RuntimeError(f"unexpected Maven artifact: {path.relative_to(root)}")
    try:
        project = ET.parse(pom).getroot()
        metadata = json.loads(module.read_text(encoding="utf-8"))
    except (ET.ParseError, json.JSONDecodeError) as error:
        raise RuntimeError("invalid Android Maven metadata") from error
    if (
        project.findtext("{*}groupId") != "dev.blengine"
        or project.findtext("{*}artifactId") != "bleng"
        or project.findtext("{*}version") != BLENG_VERSION
        or project.findtext("{*}packaging") != "aar"
        or project.find(".//{*}dependency") is not None
        or project.find("{*}parent") is not None
    ):
        raise RuntimeError("expected a dependency-free dev.blengine:bleng AAR POM")
    component = metadata.get("component", {})
    if (
        component.get("group") != "dev.blengine"
        or component.get("module") != "bleng"
        or component.get("version") != BLENG_VERSION
    ):
        raise RuntimeError("unexpected Gradle module coordinate")
    digest = hashlib.sha256(aar.read_bytes()).hexdigest()
    usages = set()
    for variant in metadata.get("variants", []):
        usages.add(variant.get("attributes", {}).get("org.gradle.usage"))
        files = variant.get("files", [])
        if (
            variant.get("dependencies")
            or variant.get("dependencyConstraints")
            or "available-at" in variant
            or len(files) != 1
            or files[0].get("name") != aar.name
            or files[0].get("url") != aar.name
            or files[0].get("sha256") != digest
        ):
            raise RuntimeError(
                f"expected only the audited AAR in Gradle variant {variant.get('name')}"
            )
    if usages != {"java-api", "java-runtime"}:
        raise RuntimeError("expected Gradle API and runtime variants")
    print(
        f"bleng_maven_audit=dev.blengine:bleng:{BLENG_VERSION} dependency-free",
        flush=True,
    )


def gradle(project: Path, *tasks: str) -> list[str]:
    return [
        "gradle",
        "-p",
        str(project),
        "--project-cache-dir",
        str(WORK_ROOT / "packaging" / "project-cache"),
        *tasks,
        "--no-daemon",
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--audit-only",
        action="store_true",
        help="audit the already staged BLEngine AAR",
    )
    args = parser.parse_args()
    try:
        print("[android-bleng] toolchain-preflight started", flush=True)
        environment = toolchain_environment(build_only=True)
        print("[android-bleng] toolchain-preflight passed", flush=True)
        environment["CARGO_TARGET_DIR"] = str(TARGET_ROOT)
        host_tag, _ = _ndk_host_tag()
        nm = (
            Path(environment["ANDROID_NDK_HOME"])
            / "toolchains/llvm/prebuilt"
            / host_tag
            / "bin"
            / ("llvm-nm.exe" if sys.platform == "win32" else "llvm-nm")
        )
        if not nm.is_file():
            raise RuntimeError(f"missing NDK llvm-nm: {nm}")
        if args.audit_only:
            audit_maven(MAVEN_ROOT)
            audit_aar(
                MAVEN_ROOT / ARTIFACT_PATH,
                nm,
                validate_bindings(GENERATED_ROOT / "kotlin"),
                library_name=BLENG_LIBRARY_NAME,
            )
            return 0
        # Only this BLEngine lane's generated and published outputs are replaced.
        print("[android-bleng] resetting staging", flush=True)
        for root in (GENERATED_ROOT, MAVEN_ROOT):
            if root.exists():
                shutil.rmtree(root)
        run_step(
            "host-library",
            [
                "cargo",
                "build",
                "--quiet",
                "--locked",
                "--manifest-path",
                str(MANIFEST),
                "--lib",
                "--release",
                "--target-dir",
                str(TARGET_ROOT),
            ],
            environment,
        )
        library = (
            TARGET_ROOT
            / "release"
            / (
                "libbleng_ffi.dll"
                if sys.platform == "win32"
                else "libbleng_ffi.dylib"
                if sys.platform == "darwin"
                else "libbleng_ffi.so"
            )
        )
        run_step(
            "generate-kotlin",
            [
                "cargo",
                "run",
                "--quiet",
                "--locked",
                "--manifest-path",
                str(MANIFEST),
                "--release",
                "--features",
                "bindgen",
                "--target-dir",
                str(TARGET_ROOT),
                "--bin",
                "uniffi-bindgen",
                "--",
                "generate",
                str(library),
                "--language",
                "kotlin",
                "--config",
                str(CONFIG),
                "--out-dir",
                str(GENERATED_ROOT / "kotlin"),
                "--no-format",
            ],
            environment,
        )
        expected = validate_bindings(GENERATED_ROOT / "kotlin")
        run_step(
            "android-native",
            [
                sys.executable,
                "-m",
                "tools.packaging.android_uniffi",
                "--manifest",
                str(MANIFEST),
                "--library-name",
                BLENG_LIBRARY_NAME,
                "--target-dir",
                str(TARGET_ROOT),
                "--output-root",
                str(GENERATED_ROOT / "jni"),
            ],
            environment,
        )
        run_step(
            "assemble-aar",
            gradle(PACKAGING_PROJECT, ":bindings:assembleRelease"),
            environment,
        )
        built = WORK_ROOT / "packaging/bindings/outputs/aar/bindings-release.aar"
        audit_aar(built, nm, expected, library_name=BLENG_LIBRARY_NAME)
        run_step(
            "publish-aar",
            gradle(
                PACKAGING_PROJECT,
                ":bindings:publishReleasePublicationToBlengRepository",
            ),
            environment,
        )
        staged = MAVEN_ROOT / ARTIFACT_PATH
        if staged.read_bytes() != built.read_bytes():
            raise RuntimeError("published BLEngine AAR differs from audited build")
        audit_maven(MAVEN_ROOT)
        audit_aar(staged, nm, expected, library_name=BLENG_LIBRARY_NAME)
        print(f"bleng_android_aar={staged}")
        return 0
    except (
        OSError,
        RuntimeError,
        subprocess.SubprocessError,
        UnicodeDecodeError,
        zipfile.BadZipFile,
    ) as error:
        print(f"android-bleng: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
