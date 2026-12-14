"""Stage the Apple `BlengFfiNative.xcframework` into the RN and Flutter SwiftPM packages."""

from __future__ import annotations

import os
import shutil
from pathlib import Path

from tools.packaging.dist import copy_file_cow

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SOURCE_PACKAGE = PROJECT_ROOT / ".work" / "staged" / "apple-bleng"
SOURCE_XCFRAMEWORK = SOURCE_PACKAGE / "BlengFfiNative.xcframework"
RN_PACKAGE = PROJECT_ROOT / "integrations" / "react-native-bleng"
FLUTTER_PACKAGE = PROJECT_ROOT / "integrations" / "flutter-bleng"
# `BlengReactNative/Package.swift` names its binary target here. A relative symlink keeps one copy
# of the ~90 MB image; npm's `files` allowlist never ships this directory.
RN_SPM_IMAGE = RN_PACKAGE / "apple" / "BlengFfiNative.xcframework"
# Both Flutter manifests use the same relative path. Flutter's `swift_package_manager`
# rsyncs `integrations/flutter-bleng/` into `build/ios/SourcePackages/` because the repo directory
# basename (`flutter-bleng`) differs from the pub package name (`flutter_bleng`), so an APFS
# copy-on-write clone (real directory, zero extra physical blocks) avoids broken relative symlinks.
FLUTTER_SPM_IMAGES = tuple(
    FLUTTER_PACKAGE / platform / "flutter_bleng" / "apple" / SOURCE_XCFRAMEWORK.name
    for platform in ("ios", "macos")
)


def stage() -> None:
    if not SOURCE_XCFRAMEWORK.is_dir():
        raise RuntimeError(
            f"missing Apple BLEngine UniFFI package: {SOURCE_PACKAGE}; "
            "run `pixi run just ffi::apple-bleng-package` first"
        )
    _link_spm_image(SOURCE_XCFRAMEWORK, RN_SPM_IMAGE)
    for destination in FLUTTER_SPM_IMAGES:
        _clone_spm_image(SOURCE_XCFRAMEWORK, destination)
    print(f"bleng_apple_spm_source={SOURCE_PACKAGE}", flush=True)


def _link_spm_image(source: Path, destination: Path) -> None:
    """Point the RN package's binary target at the staged XCFramework via a relative symlink."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink() or destination.is_file():
        destination.unlink()
    elif destination.is_dir():
        shutil.rmtree(destination)
    destination.symlink_to(
        Path(os.path.relpath(source, destination.parent)),
        target_is_directory=True,
    )
    print(f"bleng_rn_spm_image_link={destination}", flush=True)


def _clone_spm_image(source: Path, destination: Path) -> None:
    """Materialize the Flutter SwiftPM binary target using APFS copy-on-write clones."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink() or destination.is_file():
        destination.unlink()
    elif destination.is_dir():
        shutil.rmtree(destination)
    shutil.copytree(source, destination, copy_function=copy_file_cow)
    print(f"bleng_flutter_spm_image_clone={destination}", flush=True)


if __name__ == "__main__":
    stage()
