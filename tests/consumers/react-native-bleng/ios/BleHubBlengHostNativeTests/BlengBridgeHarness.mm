#import "BlengBridgeHarness.h"

#include <hermes/hermes.h>

#include <cstring>
#include <memory>
#include <string>

// The generated wrapper defines the `react`/`jsi` aliases the headers below use, so it comes first.
// Angle brackets address the pod's public headers, which is how a test target sees them.
#include <BlengReactNative/bleng_ffi.hpp>
#include <BlengReactNative/bleng_core.hpp>

extern "C" {
/// Exported by the packaged libbleng_ffi.a and used by `NativeBlengBridge.mm`.
uint32_t ffi_bleng_ffi_uniffi_contract_version(void);
int64_t bleng_central_retain(uint64_t handle);
int32_t bleng_central_retire(int64_t token);
}

namespace {

/// The generated modules only need the invoker for foreign-function callbacks, which this harness
/// never registers; a no-op invoker keeps installation synchronous.
class BlengHarnessInvoker final : public react::CallInvoker {
 public:
  void invokeAsync(react::CallFunc &&) noexcept override {}
  void invokeSync(react::CallFunc &&) override {}
};

BOOL evaluate(facebook::jsi::Runtime &runtime, const char *source) {
  try {
    return runtime
        .evaluateJavaScript(std::make_unique<jsi::StringBuffer>(source), "bleng-ubrn-harness")
        .getBool();
  } catch (...) {
    return NO;
  }
}

} // namespace

@implementation BlengBridgeHarness {
  std::unique_ptr<facebook::jsi::Runtime> _runtime;
}

- (instancetype)init {
  if ((self = [super init])) {
    try {
      _runtime = facebook::hermes::makeHermesRuntime();
      auto invoker = std::make_shared<BlengHarnessInvoker>();
      NativeBlengCore::registerModule(*_runtime, invoker);
      NativeBlengFfi::registerModule(*_runtime, invoker);
      _contractVersion = (NSInteger)ffi_bleng_ffi_uniffi_contract_version();
      _globalsInstalled = evaluate(*_runtime, R"JS(
        (() => {
          'use strict';
          return ['NativeBlengCore', 'NativeBlengFfi'].every(
            name => globalThis[name] !== undefined && globalThis[name] !== null,
          );
        })()
      )JS");
      _nativeAppleExported = evaluate(*_runtime, R"JS(
        (() => typeof NativeBlengFfi
          .ubrn_uniffi_bleng_ffi_fn_constructor_central_native_apple === 'function')()
      )JS");
    } catch (...) {
      _runtime = nullptr;
    }
    // Both answers are exact constants: a landed handle and a one-slot registry are the contract.
    _retainRejectsInvalidHandle = bleng_central_retain(0) < 0;
    _retireReportsNothingHeld = bleng_central_retire(1) == 1;
  }
  return self;
}

@end
