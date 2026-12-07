pubspec = File.read(File.join(__dir__, "..", "pubspec.yaml"))
version_match = pubspec.match(/^version:\s*([^\s#]+)/)
raise "Unable to read version from pubspec.yaml" unless version_match
package_version = version_match[1].strip

Pod::Spec.new do |spec|
  spec.name             = "flutter_bleng"
  spec.version          = package_version
  spec.summary          = "Flutter FFI plugin for the formal BLeng package line on macOS."
  spec.description      = "Thin macOS lifecycle plugin for flutter_bleng; BLE operations cross directly via dart:ffi to libbleng_ffi."
  spec.homepage         = "https://github.com/VIDLG/blengine"
  spec.license          = { :type => "MIT" }
  spec.author           = { "BLEngine contributors" => "opensource@blengine.dev" }
  spec.source           = { :path => "." }
  spec.source_files     = "Classes/**/*.swift"
  spec.platform         = :osx, "12.0"
  spec.swift_version    = "5.0"
  spec.frameworks       = "CoreBluetooth"

  spec.dependency "FlutterMacOS"
end
