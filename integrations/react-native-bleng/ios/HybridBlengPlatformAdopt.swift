import BleHubUniFfi
import NitroModules

/// One platform-identity resolution; its answer is a peripheral capability, not a link.
final class HybridBlengPlatformAdopt: HybridBlengPlatformAdoptSpec {
  private let adoption: SupervisedPlatformAdoption

  init(adoption: SupervisedPlatformAdoption) {
    self.adoption = adoption
    super.init()
  }

  func wait(timeoutMs: Double) throws -> Promise<BlengPlatformAdoptResult> {
    let adoption = self.adoption
    return blengPromise {
      BlengAdapterMapping.platformAdoptResult(await adoption.waitResult(timeoutMs: timeoutMs))
    }
  }

  func cancel() throws -> Promise<BlengReceipt> {
    let adoption = self.adoption
    return blengPromise { BlengFailureMapping.cancel(await adoption.cancelResult()) }
  }
}
