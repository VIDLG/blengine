// swift-tools-version: 5.9
import PackageDescription

// macOS SwiftPM manifest for `flutter_bleng` (Flutter >= 3.44 SwiftPM).
//
// On macOS, `hook/build.dart` bundles `libbleng_ffi.dylib` as a Dart code asset
// (`DynamicLoadingBundled`), so this SwiftPM package only compiles the thin lifecycle plugin
// and links CoreBluetooth.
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
        .target(
            name: "flutter_bleng",
            dependencies: [
                .product(name: "FlutterFramework", package: "FlutterFramework"),
            ],
            path: "Sources/flutter_bleng",
            linkerSettings: [
                .linkedFramework("CoreBluetooth"),
            ]
        ),
    ]
)
