import BlengFfi
import XCTest

/// The iOS native contract for the ubrn bridge.
///
/// The generated JSI modules and the ownership rules are the only iOS-native code left: the
/// bridge is `ios/NativeBlengBridge.mm` plus the generated `cpp/` wrappers, and every BLE decision
/// lives in the Rust image. The radio itself is not testable on a simulator, so that evidence comes
/// from the device scene lane (`BleHubBlengHostUITests`).
final class BleHubBlengHostNativeTests: XCTestCase {
  func testGeneratedHostObjectsInstallIntoAHermesRuntime() {
    let harness = BlengBridgeHarness()
    XCTAssertGreaterThan(harness.contractVersion, 0, "the image must export its UniFFI contract")
    XCTAssertTrue(harness.globalsInstalled)
    XCTAssertTrue(harness.nativeAppleExported)
  }

  func testRetentionSurfaceRefusesWhatItCannotOwn() {
    let harness = BlengBridgeHarness()
    XCTAssertTrue(harness.retainRejectsInvalidHandle)
    XCTAssertTrue(harness.retireReportsNothingHeld)
  }

  func testNativeAppleOwnerStartsAndShutsDown() async throws {
    let central = try Central.nativeApple()

    let started = try await central.start()
    XCTAssertNotNil(started.adapterSnapshot)

    let resources = try await central.shutdown()
    // A clean close reports the resources it reached; the owner keeps no native handle alive.
    XCTAssertTrue(resources.allSatisfy { $0.count == 0 })
  }
}
