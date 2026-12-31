"""Public archive names shared by the release exporter, consumers and project site."""

from dataclasses import dataclass

APPLE_TARGET = "BlengFfiNative"


@dataclass(frozen=True)
class Archive:
    package: str
    kind: str
    pattern: str

    def filename(self, version: str) -> str:
        return self.pattern.format(version=version)


REACT_NATIVE = Archive(
    "@blengine/react-native-bleng", "npm", "react-native-bleng-{version}.tgz"
)
TAURI = Archive("@blengine/tauri-bleng", "npm", "tauri-bleng-{version}.tgz")
FLUTTER = Archive("flutter_bleng", "pub", "flutter_bleng-{version}.tar.gz")
ANDROID = Archive("bleng-android", "maven", "bleng-android-maven-{version}.tar.gz")
APPLE = Archive(
    "bleng-apple", "xcframework", APPLE_TARGET + "-{version}.xcframework.zip"
)
DESKTOP = Archive("bleng-desktop", "cli", "bleng-desktop-{version}-macos-arm64.tar.gz")
SDK_ARCHIVES = (REACT_NATIVE, TAURI, FLUTTER, ANDROID, APPLE)
ARCHIVES = (*SDK_ARCHIVES, DESKTOP)
BY_PACKAGE = {archive.package: archive for archive in ARCHIVES}


@dataclass(frozen=True)
class AppleSlice:
    platform: str
    variant: str | None
    targets: dict[str, str]  # Mach-O architecture -> Rust triple
    deployment: tuple[str, str]


IOS_DEPLOYMENT = ("16.0", "IPHONEOS_DEPLOYMENT_TARGET")
SLICES = {
    "ios-device": AppleSlice(
        "ios", None, {"arm64": "aarch64-apple-ios"}, IOS_DEPLOYMENT
    ),
    "ios-simulator": AppleSlice(
        "ios",
        "simulator",
        {"arm64": "aarch64-apple-ios-sim", "x86_64": "x86_64-apple-ios"},
        IOS_DEPLOYMENT,
    ),
    "macos": AppleSlice(
        "macos",
        None,
        {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"},
        ("12.0", "MACOSX_DEPLOYMENT_TARGET"),
    ),
}
