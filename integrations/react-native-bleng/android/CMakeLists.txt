cmake_minimum_required(VERSION 3.22.1)
project(BlengBridge)

# ---------------------------------------------------------------------------------------------
# ubrn (uniffi-bindgen-react-native) JSI bindings path.
#
# Android's only native surface. This library carries the generated JSI host objects plus the
# `NativeBridge` JNI functions (src/main/cpp/bleng_bridge.cpp) that install and retire them. The React
# Native codegen module (`NativeBlengBridgeSpec`, from `specs/NativeBlengBridge.ts`) is compiled by
# the app's autolinking and forwards into these JNI entry points.
#
# Both Android and iOS use the unified ubrn JSI bridge: there is no `BlengReactNative` CMake target,
# no Nitrogen-generated Android sources, and no second `JNI_OnLoad`. iOS builds `ios/NativeBlengBridge.mm`
# through `BlengReactNative.podspec` (CocoaPods) or `Package.swift` (SwiftPM).
#
# `BLENG_FFI_ROOT` is passed by android/build.gradle (`stageBlengFfi`), which extracts
# `libbleng_ffi.so` from the resolved `dev.blengine:bleng` AAR. The bridge resolves its UniFFI
# imports through that image, so it must be linkable here and loadable at runtime.
# ---------------------------------------------------------------------------------------------

add_library(
  bleng_bridge
  SHARED
  ../cpp/generated/bleng_core.cpp
  ../cpp/generated/bleng_ffi.cpp
  src/main/cpp/bleng_bridge.cpp
)

target_compile_features(bleng_bridge PRIVATE cxx_std_20)

target_include_directories(
  bleng_bridge
  PRIVATE
  ../cpp/generated
  ../cpp/includes
)

find_package(fbjni REQUIRED CONFIG)
find_package(ReactAndroid REQUIRED CONFIG)

find_library(log-lib log)

target_link_libraries(
  bleng_bridge
  PRIVATE
  fbjni::fbjni
  ReactAndroid::jsi
  ReactAndroid::reactnative
  ${log-lib}
  android
)

if(NOT DEFINED BLENG_FFI_ROOT)
  message(
    FATAL_ERROR
      "BLENG_FFI_ROOT is not set. android/build.gradle stages libbleng_ffi.so from the resolved dev.blengine:bleng AAR and passes its directory to CMake."
  )
endif()

set(BLENG_FFI_DIR "${BLENG_FFI_ROOT}/${ANDROID_ABI}")
if(NOT EXISTS "${BLENG_FFI_DIR}/libbleng_ffi.so")
  message(
    FATAL_ERROR
      "Missing ${BLENG_FFI_DIR}/libbleng_ffi.so. Run the stageBlengFfi Gradle task before configuring this target."
  )
endif()

target_link_directories(bleng_bridge PRIVATE "${BLENG_FFI_DIR}")
target_link_libraries(bleng_bridge PRIVATE bleng_ffi)
