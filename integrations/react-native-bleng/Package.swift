// swift-tools-version: 6.0
import PackageDescription

// Swift Package Manager support for React Native's SwiftPM autolinking (react-native >= 0.88).
// CocoaPods users are unaffected: `BlengReactNative.podspec` remains the default path until
// React Native makes SwiftPM the default (0.89 target).
//
// The two ReactNative packages are resolved by the autolinker relative to
// `<app>/ios/build/generated/autolinking/libs/BlengReactNative`; this is the same hand-authored
// community-library contract Reanimated, Screens, SVG and Gesture Handler use today.
//
// The native image is a binary target. In this checkout the staging owner creates
// `apple/BlengFfiNative.xcframework` (a symlink into `.work/staged/...`). A published package
// replaces that target with `url:` + `checksum:` at release time; the bytes never enter npm.
let package = Package(
    name: "BlengReactNative",
    platforms: [.iOS("16.0")],
    products: [
        .library(name: "BlengReactNative", targets: ["BlengReactNative"]),
    ],
    dependencies: [
        .package(name: "ReactNative", path: "../../../../xcframeworks"),
        .package(name: "React-GeneratedCode", path: "../../../ios"),
    ],
    targets: [
        .binaryTarget(
            name: "BlengFfiNative",
            path: "apple/BlengFfiNative.xcframework"
        ),
        .target(
            name: "BlengReactNative",
            dependencies: [
                "BlengFfiNative",
                .product(name: "ReactHeaders", package: "ReactNative"),
                .product(name: "ReactNativeHeaders", package: "ReactNative"),
                .product(name: "ReactNativeDependenciesHeaders", package: "ReactNative"),
                .product(name: "ReactAppHeaders", package: "React-GeneratedCode"),
            ],
            path: ".",
            exclude: [
                "API.md",
                "API.zh.md",
                "BlengReactNative.podspec",
                "README.md",
                "README.zh-CN.md",
                "android",
                "apple",
                "cpp/PROVENANCE.md",
                "cpp/generated/SHA256SUMS",
                "cpp/includes/SHA256SUMS",
                "node_modules",
                "package-lock.json",
                "package.json",
                "react-native.config.js",
                "scripts",
                "site",
                "specs",
                "src",
                "tests",
                "tsconfig.json",
                "typedoc-readme.md",
                "typedoc.json",
                "ubrn.config.yaml",
                "ubrn.uniffi.toml",
            ],
            sources: ["ios", "cpp/generated", "cpp/includes"],
            publicHeadersPath: "cpp/includes",
            cSettings: [
                .headerSearchPath("cpp/generated"),
                .headerSearchPath("cpp/includes"),
            ],
            cxxSettings: [
                .headerSearchPath("cpp/generated"),
                .headerSearchPath("cpp/includes"),
            ],
            linkerSettings: [
                .linkedFramework("CoreBluetooth"),
            ]
        ),
    ],
    cxxLanguageStandard: .cxx20
)
