// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "BlengFfi",
    platforms: [
        .iOS(.v16),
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
        .target(
            name: "BlengFfi",
            dependencies: ["BlengFfiNative"],
            path: "Sources/BlengFfi",
            // The combined image carries the Rust Apple backend, so the final link needs the
            // framework the backend's objc2 calls resolve against. A static archive cannot carry
            // that dependency for its consumer; the package declares it once here.
            linkerSettings: [.linkedFramework("CoreBluetooth")]
        ),
    ]
)
