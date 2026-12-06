// JNI install for the ubrn (uniffi-bindgen-react-native) bindings path.
//
// This is the package's only Android native surface: `android/CMakeLists.txt` builds it as
// `libbleng_bridge.so`, next to the UniFFI image extracted from `dev.blengine:bleng`.
//
// It does exactly one thing: write the two generated JSI host objects (`NativeBlengCore`,
// `NativeBlengFfi`) into the running Hermes runtime. That step has no Rust
// equivalent: a JSI runtime is only reachable from the C++ that React Native hands it to, ubrn's
// generated registration is C++, and the `CallInvokerHolder` the modules need is an fbjni hybrid
// object whose `CallInvoker` no Java or Rust caller can retrieve.
//
// Retaining and retiring the Rust owner is deliberately *not* here. That is a UniFFI object
// lifetime, driven by `Central::shutdown` and the multi-slot retention registry, so it lives in
// the image (`crates/bleng-ffi/src/retention/android.rs`) behind
// `dev.blengine.bleng.rust.CentralLifetime`.

#include <ReactCommon/CallInvokerHolder.h>
#include <fbjni/fbjni.h>
#include <jsi/jsi.h>

#include "bleng_core.hpp"
#include "bleng_ffi.hpp"

extern "C" {
// Exported by the packaged libbleng_ffi.so. The generated header exposes the JSI host object,
// not the image's contract-version symbol, so this one declaration is unavoidable here.
uint32_t ffi_bleng_ffi_uniffi_contract_version();
}

extern "C" JNIEXPORT jint JNICALL
Java_dev_blengine_reactnative_bridge_NativeBridge_installBindings(JNIEnv*, jobject, jlong pointer,
                                                                 jobject holder) {
    using namespace facebook;
    if (!pointer || !holder) {
        return -1;
    }
    try {
        auto holderRef =
            jni::static_ref_cast<react::CallInvokerHolder::javaobject>(jni::make_local(holder));
        auto* holderCthis = holderRef ? holderRef->cthis() : nullptr;
        if (!holderCthis) {
            return -1;
        }
        auto invoker = holderCthis->getCallInvoker();
        if (!invoker) {
            return -1;
        }
        auto& rt = *reinterpret_cast<jsi::Runtime*>(pointer);
        // The generated host objects register JSI functions only Hermes can serve. Refuse instead
        // of writing a runtime this bridge was not verified against.
        if (!rt.global().hasProperty(rt, "HermesInternal")) {
            return -1;
        }
        NativeBlengCore::registerModule(rt, invoker);
        NativeBlengFfi::registerModule(rt, invoker);
        return static_cast<jint>(ffi_bleng_ffi_uniffi_contract_version());
    } catch (...) {
        return -1;
    }
}
