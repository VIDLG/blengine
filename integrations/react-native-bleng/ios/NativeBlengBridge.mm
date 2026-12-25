#if !__has_feature(objc_arc)
#error "NativeBlengBridge.mm must be compiled with Objective-C ARC (-fobjc-arc)"
#endif

#import "NativeBlengBridge.h"

#import <ReactCommon/CallInvoker.h>
#import <ReactCommon/TurboModule.h>
#import <jsi/jsi.h>

#include <cstdint>
#include <dispatch/dispatch.h>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

// The generated wrapper declares the `react`/`jsi` aliases the runtime headers expect, so it is
// included first; both namespaces then register into the runtime.
#include "bleng_ffi.hpp"
#include "bleng_core.hpp"

extern "C" {
// Exported by the packaged libbleng_ffi.a.
uint32_t ffi_bleng_ffi_uniffi_contract_version();
// The image's owner retention surface (`crates/bleng-ffi/src/retention/abi.rs`): a positive
// token from retain, and 0/1/2/3/4 from retire (retired, nothing held, timed out, failed, stale).
int64_t bleng_central_retain(uint64_t handle);
int32_t bleng_central_retire(int64_t token);
}

namespace {

using namespace facebook;
using namespace facebook::react;

/**
 * The JSI-facing module. One instance per React runtime.
 *
 * `install` writes the two generated host objects; `hold`/`retire` forward to the image so the
 * Rust owner outlives the JS handle and is closed when this runtime is torn down. The destructor is
 * the iOS analogue of Android's `invalidate()`: TurboModuleManager releases the module when the
 * engine goes away, and that is the only reliable teardown signal here.
 */
class BlengBridgeJSI : public ObjCTurboModule {
public:
  explicit BlengBridgeJSI(const ObjCTurboModule::InitParams& params)
      : ObjCTurboModule(params),
        callInvoker_(params.jsInvoker),
        retireGroup_(dispatch_group_create()) {
    methodMap_["install"] = MethodMetadata{0, &installHost};
    methodMap_["hold"] = MethodMetadata{1, &holdHost};
    methodMap_["retire"] = MethodMetadata{1, &retireHost};
  }

  ~BlengBridgeJSI() override {
    retireOwned();
  }

  BlengBridgeJSI(const BlengBridgeJSI&) = delete;
  BlengBridgeJSI& operator=(const BlengBridgeJSI&) = delete;

private:
  static jsi::Value installHost(jsi::Runtime& rt, TurboModule& module, const jsi::Value*, size_t) {
    auto& self = static_cast<BlengBridgeJSI&>(module);
    if (self.installed_) {
      return jsi::Value(static_cast<double>(self.contractVersion_));
    }
    if (!self.callInvoker_) {
      return jsi::Value(-1);
    }
    // The generated host objects register JSI functions only Hermes can serve. Refuse instead of
    // writing a runtime this bridge was not verified against.
    if (!rt.global().hasProperty(rt, "HermesInternal")) {
      return jsi::Value(-1);
    }
    try {
      NativeBlengCore::registerModule(rt, self.callInvoker_);
      NativeBlengFfi::registerModule(rt, self.callInvoker_);
      self.contractVersion_ = static_cast<int64_t>(ffi_bleng_ffi_uniffi_contract_version());
      self.installed_ = true;
      return jsi::Value(static_cast<double>(self.contractVersion_));
    } catch (...) {
      return jsi::Value(-1);
    }
  }

  static bool parseOwnerId(const std::string& text, uint64_t& out) {
    if (text.empty() || text[0] < '0' || text[0] > '9') {
      return false;
    }
    try {
      size_t consumed = 0;
      const uint64_t parsed = std::stoull(text, &consumed, 10);
      if (consumed != text.size() || parsed == 0) {
        return false;
      }
      out = parsed;
      return true;
    } catch (...) {
      return false;
    }
  }

  static jsi::Value holdHost(jsi::Runtime& rt, TurboModule& module, const jsi::Value* args, size_t count) {
    auto& self = static_cast<BlengBridgeJSI&>(module);
    if (count < 1 || !args[0].isString()) {
      return jsi::Value(false);
    }
    uint64_t ownerId = 0;
    if (!parseOwnerId(args[0].asString(rt).utf8(rt), ownerId)) {
      return jsi::Value(false);
    }
    // Check teardown, retain, and enter `retireGroup_` under `tokensMutex_` (`bleng_central_retain`
    // is non-blocking O(1)) so `holdHost` can never race `~BlengBridgeJSI() -> retireOwned()` or
    // allow `dispatch_group_wait` to return before a superseded token's retirement starts.
    int64_t supersededToken = 0;
    dispatch_group_t supersededGroup = nullptr;
    int64_t lateTornDownToken = 0;
    dispatch_group_t lateTornDownGroup = nullptr;
    bool wasTornDown = false;
    {
      std::lock_guard<std::mutex> lock(self.tokensMutex_);
      if (self.tornDown_) {
        wasTornDown = true;
        // Retire a Central constructed concurrently with React runtime teardown so its
        // CoreBluetooth process lease cannot outlive teardown.
        const int64_t token = bleng_central_retain(ownerId);
        if (token > 0) {
          lateTornDownToken = token;
          lateTornDownGroup = self.retireGroup_;
          dispatch_group_enter(lateTornDownGroup);
        }
      } else {
        const int64_t token = bleng_central_retain(ownerId);
        if (token <= 0) {
          return jsi::Value(false);
        }
        auto it = self.tokens_.find(ownerId);
        if (it != self.tokens_.end() && it->second != token) {
          supersededToken = it->second;
          supersededGroup = self.retireGroup_;
          dispatch_group_enter(supersededGroup);
        }
        self.tokens_[ownerId] = token;
      }
    }
    if (lateTornDownToken > 0) {
      dispatchRetireEntered(lateTornDownToken, lateTornDownGroup);
      return jsi::Value(false);
    }
    if (wasTornDown) {
      return jsi::Value(false);
    }
    if (supersededToken > 0) {
      dispatchRetireEntered(supersededToken, supersededGroup);
    }
    return jsi::Value(true);
  }

  static jsi::Value retireHost(jsi::Runtime& rt, TurboModule& module, const jsi::Value* args, size_t count) {
    auto& self = static_cast<BlengBridgeJSI&>(module);
    std::vector<int64_t> tokens;
    dispatch_group_t group = self.retireGroup_;
    if (count >= 1 && args[0].isString()) {
      const std::string text = args[0].asString(rt).utf8(rt);
      if (!text.empty()) {
        uint64_t ownerId = 0;
        if (!parseOwnerId(text, ownerId)) {
          return jsi::Value(false);
        }
        std::lock_guard<std::mutex> lock(self.tokensMutex_);
        auto it = self.tokens_.find(ownerId);
        if (it != self.tokens_.end()) {
          if (it->second > 0) {
            tokens.push_back(it->second);
            dispatch_group_enter(group);
          }
          self.tokens_.erase(it);
        }
      } else {
        std::lock_guard<std::mutex> lock(self.tokensMutex_);
        tokens = self.drainAllEnteredLocked();
      }
    } else {
      std::lock_guard<std::mutex> lock(self.tokensMutex_);
      tokens = self.drainAllEnteredLocked();
    }
    for (int64_t token : tokens) {
      dispatchRetireEntered(token, group);
    }
    return jsi::Value(true);
  }

  // Must be called with `tokensMutex_` held. Enters `retireGroup_` once per positive token while
  // the lock is held so `retireOwned()` can never observe an empty map and finish waiting before
  // these retirements are enqueued.
  std::vector<int64_t> drainAllEnteredLocked() {
    std::vector<int64_t> tokens;
    tokens.reserve(tokens_.size());
    for (const auto& entry : tokens_) {
      if (entry.second > 0) {
        tokens.push_back(entry.second);
        dispatch_group_enter(retireGroup_);
      }
    }
    tokens_.clear();
    return tokens;
  }

  static void dispatchRetireEntered(int64_t token, dispatch_group_t group) {
    // Capture `group` by value (never `this`) so blocks outliving a timed-out destructor never UAF.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
      bleng_central_retire(token);
      dispatch_group_leave(group);
    });
  }

  void retireOwned() {
    std::vector<int64_t> tokens;
    dispatch_group_t group = retireGroup_;
    {
      std::lock_guard<std::mutex> lock(tokensMutex_);
      tornDown_ = true;
      tokens = drainAllEnteredLocked();
    }
    for (int64_t token : tokens) {
      dispatchRetireEntered(token, group);
    }
    // Wait for both newly drained tokens and any earlier off-thread `retireHost` / `holdHost`
    // tasks so a successor React runtime does not race the process-level CoreBluetooth lease.
    dispatch_group_wait(group, dispatch_time(DISPATCH_TIME_NOW, 12LL * NSEC_PER_SEC));
  }

  std::shared_ptr<CallInvoker> callInvoker_;
  dispatch_group_t retireGroup_;
  std::mutex tokensMutex_;
  std::unordered_map<uint64_t, int64_t> tokens_;
  bool tornDown_ = false;
  int64_t contractVersion_ = -1;
  bool installed_ = false;
};

} // namespace

@implementation NativeBlengBridge

RCT_EXPORT_MODULE(NativeBlengBridge)

- (std::shared_ptr<facebook::react::TurboModule>)getTurboModule:
    (const facebook::react::ObjCTurboModule::InitParams&)params {
  return std::make_shared<BlengBridgeJSI>(params);
}

@end
