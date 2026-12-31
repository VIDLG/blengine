"""Synthetic native release assets for packaging and audit tests."""

import hashlib
import io
import json
import plistlib
import struct
import zipfile
from pathlib import Path

from tools.packaging import android_aar as package
from tools.tests.support.packaging import write_swift_package


def write_release_cli(directory: Path, version: str, *, platform: int = 1) -> Path:
    binary = directory / "bleng-desktop"
    library = (
        b"/System/Library/Frameworks/CoreBluetooth.framework/Versions/A/CoreBluetooth\0"
    )
    library += bytes(-len(library) % 8)
    commands = struct.pack("<6I", 0x32, 24, platform, 0, 0, 0)
    commands += struct.pack("<6I", 0xC, 24 + len(library), 24, 0, 0, 0) + library
    header = struct.pack("<8I", 0xFEEDFACF, 0x100000C, 0, 2, 2, len(commands), 0, 0)
    binary.write_bytes(header + commands + version.encode())
    binary.chmod(0o755)
    return binary


def write_release_apple(directory: Path) -> Path:
    slices = {
        "ios-arm64": ("ios", ["arm64"]),
        "ios-arm64_x86_64-simulator": ("ios", ["arm64", "x86_64"]),
        "macos-arm64_x86_64": ("macos", ["arm64", "x86_64"]),
    }
    source = write_swift_package(directory, slices=tuple(slices))
    libraries = []
    for identifier, (platform, architectures) in slices.items():
        headers = (
            source
            / "BlengFfiNative.xcframework"
            / identifier
            / "Headers"
            / "BlengFfiNative"
        )
        headers.mkdir(parents=True, exist_ok=True)
        (headers / "module.modulemap").write_text(
            'module bleng_coreFFI {\n    header "bleng_coreFFI.h"\n}\n',
            encoding="utf-8",
        )
        (headers / "bleng_coreFFI.h").write_text("// core\n", encoding="utf-8")
        (headers / "bleng_ffiFFI.h").write_text("// ffi\n", encoding="utf-8")
        library = {
            "HeadersPath": "Headers",
            "LibraryIdentifier": identifier,
            "LibraryPath": "libfake.a",
            "SupportedPlatform": platform,
            "SupportedArchitectures": architectures,
        }
        if identifier.endswith("-simulator"):
            library["SupportedPlatformVariant"] = "simulator"
        libraries.append(library)
    (source / "BlengFfiNative.xcframework/Info.plist").write_bytes(
        plistlib.dumps({"AvailableLibraries": libraries})
    )
    return source


EXPECTED_CLASSES = {
    f"dev/blengine/bleng/rust/{name}.class"
    for name in ("BlengSeam", "CentralLifetime", "CompanionDeviceService")
}
MANIFEST = (
    package.PACKAGING_PROJECT / "bindings/src/main/AndroidManifest.xml"
).read_text(encoding="utf-8")
SEAM_RULE = "-keep class dev.blengine.bleng.rust.** { *; }"


def write_aar(
    aar: Path,
    classes: set[str] = EXPECTED_CLASSES,
    consumer_rules: str = SEAM_RULE,
    manifest: str = MANIFEST,
    class_bytes: bytes = b"class",
    swap_abis: bool = False,
) -> None:
    classes_buffer = io.BytesIO()
    with zipfile.ZipFile(classes_buffer, "w") as archive:
        for name in sorted(classes):
            archive.writestr(name, class_bytes)
    with zipfile.ZipFile(aar, "w") as archive:
        archive.writestr("AndroidManifest.xml", manifest)
        archive.writestr("classes.jar", classes_buffer.getvalue())
        archive.writestr("proguard.txt", consumer_rules)
        for abi, machine in (("arm64-v8a", 183), ("x86_64", 62)):
            if swap_abis:
                machine = 62 if abi == "arm64-v8a" else 183
            header = (
                b"\x7fELF\x02\x01\x01"
                + bytes(9)
                + b"\x03\x00"
                + machine.to_bytes(2, "little")
                + bytes(44)
            )
            archive.writestr(f"jni/{abi}/libbleng_ffi.so", header)


def write_release_android(root: Path, version: str) -> Path:
    """A Java-only AAR with the POM and both Gradle variants used by real consumers."""
    aar = root / Path(f"dev/blengine/bleng/{version}/bleng-{version}.aar")
    aar.parent.mkdir(parents=True)
    write_aar(aar)
    pom = aar.with_suffix(".pom")
    module = aar.with_suffix(".module")
    project = (
        '<project xmlns="http://maven.apache.org/POM/4.0.0">'
        "<groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
        f"<version>{version}</version><packaging>aar</packaging></project>"
    )
    artifact = {
        "name": aar.name,
        "url": aar.name,
        "sha256": hashlib.sha256(aar.read_bytes()).hexdigest(),
    }
    variants = [
        {"attributes": {"org.gradle.usage": usage}, "files": [artifact]}
        for usage in ("java-api", "java-runtime")
    ]
    metadata = {
        "component": {
            "group": "dev.blengine",
            "module": "bleng",
            "version": version,
        },
        "variants": variants,
    }
    pom.write_text(project, encoding="utf-8")
    module.write_text(json.dumps(metadata), encoding="utf-8")
    return aar
