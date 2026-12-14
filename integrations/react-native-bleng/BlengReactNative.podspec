require "json"

package = JSON.parse(File.read(File.join(__dir__, "package.json")))

# Autolinking discovery marker for `@react-native-community/cli-config-apple` (RN 0.89 / CLI 21.x).
#
# BLEngine's iOS build uses Swift Package Manager exclusively (`Package.swift` + `swiftpmConfig`).
# CocoaPods installation is retired. RN CLI 21.x's `getDependencyConfig` still checks for a
# `*.podspec` file to populate `autolinking.json` (`platforms.ios`) before `generate-spm-autolinking`
# hands off to `Package.swift`; this minimal stub exists solely for that CLI discovery contract and
# can be removed once `@react-native-community/cli-config-apple` detects `Package.swift` directly.
Pod::Spec.new do |spec|
  spec.name         = "BlengReactNative"
  spec.version      = package["version"]
  spec.summary      = package["description"]
  spec.homepage     = "https://github.com/VIDLG/blengine"
  spec.license      = { :type => "MIT" }
  spec.authors      = "BLEngine contributors"
  spec.source       = { :path => "." }
  spec.platforms    = { :ios => "16.0" }
end
