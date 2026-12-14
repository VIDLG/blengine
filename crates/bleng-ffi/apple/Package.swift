// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "BlengFfi",
    platforms: [
        .iOS(.v16),
        .macOS(.v12),
    ],
    products: [
        .library(
            name: "BlengFfi",
            targets: ["BlengFfi"]
        ),
    ],
    targets: [
        .binaryTarget(
            name: "BlengFfiNative",
            path: "BlengFfiNative.xcframework"
        ),
        .systemLibrary(name: "BlengFfiModules"),
        .target(
            name: "BlengFfi",
            dependencies: ["BlengFfiNative", "BlengFfiModules"],
            path: "Sources/BlengFfi",
            // The combined image carries the Rust Apple backend, so the final link needs the
            // framework the backend's objc2 calls resolve against. A static archive cannot carry
            // that dependency for its consumer; the package declares it once here.
            linkerSettings: [.linkedFramework("CoreBluetooth")]
        ),
    ]
)
