"""Archive and SwiftPM fixtures shared by packaging tests."""

from __future__ import annotations

import io
import tarfile
from pathlib import Path


def write_tarball(path: Path, files: dict[str, str]) -> None:
    with tarfile.open(path, "w:gz") as archive:
        for name, content in files.items():
            data = content.encode("utf-8")
            info = tarfile.TarInfo(f"package/{name}")
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


def read_tar_text(path: Path, member: str) -> str:
    with tarfile.open(path, "r:gz") as archive:
        stream = archive.extractfile(member)
        if stream is None:
            raise AssertionError(f"not a file in {path}: {member}")
        return stream.read().decode("utf-8")


def write_swift_package(
    directory: Path,
    name: str = "BlengFfi",
    framework: str | None = "BlengFfiNative.xcframework",
    slices: tuple[str, ...] = ("ios-arm64",),
) -> Path:
    """A staged SwiftPM package directory: `Package.swift` (+ optional XCFramework and Swift sources)."""
    directory.mkdir(parents=True, exist_ok=True)
    targets = []
    if framework:
        stem = framework.removesuffix(".xcframework")
        targets.append(
            f'        .binaryTarget(\n            name: "{stem}",\n            path: "{framework}"\n        ),'
        )
    targets.append(f'        .target(name: "{name}", path: "Sources/{name}"),')
    manifest = (
        "// swift-tools-version: 5.9\n"
        "import PackageDescription\n"
        "let package = Package(\n"
        f'    name: "{name}",\n'
        "    targets: [\n" + "\n".join(targets) + "\n    ]\n)\n"
    )
    (directory / "Package.swift").write_text(manifest, encoding="utf-8")
    (directory / "Sources" / name).mkdir(parents=True, exist_ok=True)
    (directory / "Sources" / name / "source.swift").write_text(
        "// swift\n", encoding="utf-8"
    )
    (directory / ".swiftpm" / "xcode").mkdir(parents=True, exist_ok=True)
    (directory / ".swiftpm" / "xcode" / "cache.db").write_bytes(b"cache")
    if framework:
        for identifier in slices:
            slice_dir = directory / framework / identifier
            slice_dir.mkdir(parents=True, exist_ok=True)
            (slice_dir / "libfake.a").write_bytes(b"static library")
        (directory / framework).mkdir(parents=True, exist_ok=True)
        (directory / framework / "Info.plist").write_text(
            "<plist/>\n", encoding="utf-8"
        )
    return directory
