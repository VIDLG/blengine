// swift-tools-version: 5.9
import PackageDescription

// iOS SwiftPM manifest for `flutter_bleng` (Flutter >= 3.44 SwiftPM).
//
// In a local checkout the staging helper populates `apple/BlengFfiNative.xcframework`
// (git-ignored and excluded from pub archives). A published release rewrites the `.binaryTarget`
// to `url:` + `checksum:` pointing at the GitHub Release asset.
let package = Package(
    name: "flutter_bleng",
    platforms: [
        .iOS("16.0"),
    ],
    products: [
        .library(
            name: "flutter-bleng",
            targets: ["flutter_bleng"]
        ),
    ],
    dependencies: [
        .package(name: "FlutterFramework", path: "../FlutterFramework"),
    ],
    targets: [
        .binaryTarget(
            name: "BlengFfiNative",
            path: "apple/BlengFfiNative.xcframework"
        ),
        .target(
            name: "CBlengFfiAnchor",
            dependencies: ["BlengFfiNative"],
            path: "Sources/CBlengFfiAnchor",
            publicHeadersPath: "include"
        ),
        .target(
            name: "flutter_bleng",
            dependencies: [
                .product(name: "FlutterFramework", package: "FlutterFramework"),
                "BlengFfiNative",
                "CBlengFfiAnchor",
            ],
            path: "Sources/flutter_bleng",
            linkerSettings: [
                .linkedFramework("CoreBluetooth"),
            ]
        ),
    ]
)
