"""Synthetic Apple release asset with Xcode's static-library layout."""

import plistlib
from pathlib import Path

from tools.tests.support.packaging import write_swift_package


def write_release_apple(directory: Path) -> Path:
    slices = {
        "ios-arm64": ("ios", ["arm64"]),
        "ios-arm64_x86_64-simulator": ("ios", ["arm64", "x86_64"]),
        "macos-arm64_x86_64": ("macos", ["arm64", "x86_64"]),
    }
    source = write_swift_package(directory, slices=tuple(slices))
    libraries = []
    for identifier, (platform, architectures) in slices.items():
        library = {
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
