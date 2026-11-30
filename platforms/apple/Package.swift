// swift-tools-version: 5.9
import Foundation
import PackageDescription

// The selected UniFFI package is a build input, not a checkout-relative dependency. Two things
// can name it:
//
// * `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` — what the staging recipes set for host `swift build` and
//   for the RN lanes. Absolute, and the caller decides the flavour.
// * the repository's staging directory, relative to this package — because Xcode evaluates
//   manifests through `cargo tauri ios build` without the caller's environment, so the iOS app
//   cannot see the variable. See `platforms/apple-host/Package.swift` for the same
//   rule; both manifests must agree on the path so SwiftPM resolves one package, not two.
//
// A `fatalError` here is not an option: it spins inside SwiftPM's captured output instead of
// reporting, while a missing path fails immediately and names itself.
let environmentPath = ProcessInfo.processInfo.environment["BLEHUB_APPLE_UNIFFI_PACKAGE_PATH"]
let stagedPath = "../../.work/staged/apple-production-bindings"
let uniffiPackagePath: String = environmentPath.flatMap { path in
    FileManager.default.fileExists(atPath: path + "/Package.swift") ? path : nil
} ?? stagedPath

let package = Package(
    name: "BleHubApple",
    platforms: [
        .iOS(.v16),
        .macOS(.v13),
    ],
    products: [
        .library(
            name: "BleHubApple",
            targets: ["BleHubApple"]
        ),
    ],
    dependencies: [
        .package(
            name: "BleHubUniFfiPackage",
            path: uniffiPackagePath
        ),
    ],
    targets: [
        .target(
            name: "BleHubApple",
            dependencies: [
                .product(
                    name: "BleHubUniFfi",
                    package: "BleHubUniFfiPackage"
                ),
            ]
        ),
        .testTarget(
            name: "BleHubAppleTests",
            dependencies: ["BleHubApple"],
        ),
    ]
)
