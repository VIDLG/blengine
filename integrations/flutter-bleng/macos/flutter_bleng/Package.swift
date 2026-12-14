// swift-tools-version: 5.9
import PackageDescription

// macOS SwiftPM manifest for `flutter_bleng` (Flutter >= 3.44 SwiftPM).
//
// The local binary target shares the static Apple XCFramework with iOS. Release
// packaging replaces the staged path with the archive URL and checksum.
let package = Package(
    name: "flutter_bleng",
    platforms: [
        .macOS("12.0"),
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
