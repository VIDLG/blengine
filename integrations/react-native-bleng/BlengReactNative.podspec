require "json"

package = JSON.parse(File.read(File.join(__dir__, "package.json")))

Pod::Spec.new do |spec|
  spec.name         = "BlengReactNative"
  spec.version      = package["version"]
  spec.summary      = package["description"]
  spec.description  = "React Native bridge for the formal BLeng package line (ubrn JSI on iOS and Android)."
  spec.homepage     = package["homepage"] || "https://github.com/VIDLG/blengine"
  spec.authors      = "BLEngine contributors"
  spec.license      = { :type => "MIT" }
  spec.source       = { :path => "." }
  spec.platforms    = { :ios => "16.0" }

  # The ubrn bindings: the generated JSI host objects plus the one ObjC++ module that installs
  # them and forwards owner retention to the image. The Rust image itself (and its C symbols) comes
  # from `BlengFfi`, whose podspec force-loads `libbleng_ffi.a`.
  spec.source_files = [
    "ios/NativeBlengBridge.h",
    "ios/NativeBlengBridge.mm",
    "cpp/generated/**/*.{hpp,cpp}",
    "cpp/includes/**/*.h",
  ]
  spec.pod_target_xcconfig = {
    "HEADER_SEARCH_PATHS" => "$(inherited) \"${PODS_TARGET_SRCROOT}/cpp/generated\" \"${PODS_TARGET_SRCROOT}/cpp/includes\"",
    "CLANG_CXX_LANGUAGE_STANDARD" => "c++20",
    "GCC_ENABLE_CPP_EXCEPTIONS" => "YES",
    "GCC_ENABLE_CPP_RTTI" => "YES",
  }
  # The Rust Apple backend creates a CoreBluetooth central in this process.
  spec.frameworks = "CoreBluetooth"

  spec.dependency "BlengFfi"

  # Explicit hook dependencies also support standalone `pod ipc spec` validation.
  spec.dependency "React-Core"
  spec.dependency "React-jsi"
  spec.dependency "ReactCommon/turbomodule/core"
end
