"""Portable, toolchain-free Android AAR and Maven metadata verification."""

from __future__ import annotations

import io
import json
import re
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

from tools.io.digest import sha256_file

PROJECT_ROOT = Path(__file__).resolve().parents[2]
BLENG_VERSION = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
ARTIFACT_PATH = Path(f"dev/blengine/bleng/{BLENG_VERSION}/bleng-{BLENG_VERSION}.aar")
DEFAULT_LIBRARY_NAME = "libbleng_ffi.so"
ANDROID_ABIS = ("arm64-v8a", "x86_64")
ELF_MACHINE = {"arm64-v8a": 183, "x86_64": 62}  # EM_AARCH64, EM_X86_64
FORBIDDEN = (
    "foreignprobe",
    "foreign_probe",
    "asyncprobe",
    "async_spike",
    "ffi_test",
    "test_harness",
    "toy",
)
REQUIRED_CLASSES = {
    "dev/blengine/bleng/rust/BlengSeam.class",
    "dev/blengine/bleng/rust/CompanionDeviceService.class",
    "dev/blengine/bleng/rust/CentralLifetime.class",
}
REQUIRED_CONSUMER_RULES = ("-keep class dev.blengine.bleng.rust.** { *; }",)


def artifact_path(version: str | None = None) -> Path:
    if version is None or version == BLENG_VERSION:
        return ARTIFACT_PATH
    return Path(f"dev/blengine/bleng/{version}/bleng-{version}.aar")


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
    expected_images = {f"jni/{abi}/{library_name}" for abi in ANDROID_ABIS}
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
    for abi in ANDROID_ABIS:
        image = f"jni/{abi}/{library_name}"
        data = archive.read(image)
        if (
            not data.startswith(b"\x7fELF\x02\x01")  # ELF64, little-endian
            or int.from_bytes(data[16:18], "little") != 3  # ET_DYN
            or int.from_bytes(data[18:20], "little") != ELF_MACHINE[abi]
        ):
            raise RuntimeError(f"wrong ELF for {abi}: {image}")


def audit_maven(root: Path, *, version: str | None = None) -> None:
    """Gradle reads .module in preference to the POM. Both must be dependency-free."""
    expected_version = BLENG_VERSION if version is None else version
    aar = root / artifact_path(expected_version)
    pom = aar.with_suffix(".pom")
    module = aar.with_suffix(".module")
    published = {aar, pom, module, aar.parent.parent / "maven-metadata.xml"}
    for path in root.rglob("*"):
        if path.is_symlink():
            raise RuntimeError(f"symlink in Maven repository: {path.relative_to(root)}")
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
        or project.findtext("{*}version") != expected_version
        or project.findtext("{*}packaging") != "aar"
        or project.find(".//{*}dependency") is not None
        or project.find("{*}parent") is not None
    ):
        raise RuntimeError("expected a dependency-free dev.blengine:bleng AAR POM")
    component = metadata.get("component", {})
    if (
        component.get("group") != "dev.blengine"
        or component.get("module") != "bleng"
        or component.get("version") != expected_version
    ):
        raise RuntimeError("unexpected Gradle module coordinate")
    digest = sha256_file(aar)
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
        f"bleng_maven_audit=dev.blengine:bleng:{expected_version} dependency-free",
        flush=True,
    )
