"""Stage the formal Apple BLeng packages outside the React Native source tree."""

from __future__ import annotations

import os
import shutil
from pathlib import Path

from tools.packaging.dist import copy_file_cow

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SOURCE_PACKAGE = PROJECT_ROOT / ".work" / "staged" / "apple-bleng"
DESTINATION = PROJECT_ROOT / ".work" / "staged" / "apple-bleng-react-native"
RN_PACKAGE = PROJECT_ROOT / "integrations" / "react-native-bleng"
# `BlengReactNative/Package.swift` names its binary target here. A symlink keeps one copy of the
# 90 MB image; npm's `files` allowlist never ships this directory.
SPM_IMAGE = RN_PACKAGE / "apple" / "BlengFfiNative.xcframework"

BLENG_VERSION = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()

BLENG_FFI_PODSPEC = """Pod::Spec.new do |spec|
  spec.name         = "BlengFfi"
  spec.version      = "__BLENG_VERSION__"
  spec.summary      = "Staged BLeng Stable UniFFI Swift bindings"
  spec.description  = "Generated React Native BLeng dependency for the combined UniFFI image."
  spec.homepage     = "https://github.com/VIDLG/blengine"
  spec.authors      = "BLeng contributors"
  spec.license      = { :type => "MIT" }
  spec.source       = { :path => "." }

  spec.platforms    = { :ios => "16.0" }
  spec.module_name  = "BlengFfi"
  spec.frameworks   = "CoreBluetooth"
  spec.source_files = "Sources/BlengFfi/*.swift"
  spec.vendored_frameworks = "BlengFfiNative.xcframework"
  spec.prefix_header_contents = <<-HEADER
#include "bleng_coreFFI.h"
#include "bleng_ffiFFI.h"
HEADER
  spec.pod_target_xcconfig = {
    "DEFINES_MODULE" => "YES",
    "SWIFT_INSTALL_OBJC_HEADER" => "NO",
  }
  spec.user_target_xcconfig = {
    "OTHER_LDFLAGS[sdk=iphonesimulator*]" => "$(inherited) -force_load \\\"#{File.join(__dir__, "BlengFfiNative.xcframework", "ios-arm64_x86_64-simulator", "libbleng_ffi.a")}\\\"",
    "OTHER_LDFLAGS[sdk=iphoneos*]" => "$(inherited) -force_load \\\"#{File.join(__dir__, "BlengFfiNative.xcframework", "ios-arm64", "libbleng_ffi.a")}\\\"",
  }
end
""".replace("__BLENG_VERSION__", BLENG_VERSION)


def stage() -> None:
    if not SOURCE_PACKAGE.is_dir():
        raise RuntimeError(
            f"missing Apple BLeng UniFFI package: {SOURCE_PACKAGE}; "
            "run `pixi run just ffi apple-bleng-package` first"
        )
    shutil.rmtree(DESTINATION, ignore_errors=True)
    destination_uniffi = DESTINATION / "BlengFfi"
    shutil.copytree(SOURCE_PACKAGE, destination_uniffi, copy_function=copy_file_cow)
    (destination_uniffi / "BlengFfi.podspec").write_text(
        BLENG_FFI_PODSPEC,
        encoding="utf-8",
        newline="\n",
    )
    _link_spm_image(destination_uniffi / "BlengFfiNative.xcframework")
    print(f"bleng_apple_react_native_staging={DESTINATION}", flush=True)


def _link_spm_image(source: Path) -> None:
    """Point the RN package's binary target at the staged image.

    SwiftPM needs the target inside the package directory. The repository checkout gets a
    relative symlink (one image copy); a published package replaces `Package.swift`'s binary
    target with `url:` + `checksum:` instead, so this directory is for local/repo resolution.
    """
    SPM_IMAGE.parent.mkdir(parents=True, exist_ok=True)
    if SPM_IMAGE.is_symlink() or SPM_IMAGE.is_file():
        SPM_IMAGE.unlink()
    elif SPM_IMAGE.is_dir():
        shutil.rmtree(SPM_IMAGE)
    SPM_IMAGE.symlink_to(
        Path(os.path.relpath(source, SPM_IMAGE.parent)),
        target_is_directory=True,
    )
    print(f"bleng_spm_image_link={SPM_IMAGE}", flush=True)


if __name__ == "__main__":
    stage()
