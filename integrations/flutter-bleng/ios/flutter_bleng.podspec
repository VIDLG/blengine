pubspec = File.read(File.join(__dir__, "..", "pubspec.yaml"))
version_match = pubspec.match(/^version:\s*([^\s#]+)/)
raise "Unable to read version from pubspec.yaml" unless version_match
package_version = version_match[1].strip

Pod::Spec.new do |spec|
  spec.name             = "flutter_bleng"
  spec.version          = package_version
  spec.summary          = "Flutter FFI plugin for the formal BLeng package line."
  spec.description      = "Thin iOS lifecycle plugin for flutter_bleng; BLE operations cross directly via dart:ffi to BlengFfi."
  spec.homepage         = "https://github.com/VIDLG/blengine"
  spec.license          = { :type => "MIT" }
  spec.author           = { "BLEngine contributors" => "opensource@blengine.dev" }
  spec.source           = { :path => "." }
  spec.source_files     = "Classes/**/*.swift"
  spec.platform         = :ios, "16.0"
  spec.swift_version    = "5.0"
  spec.frameworks       = "CoreBluetooth"

  spec.dependency "Flutter"
  spec.dependency "BlengFfi"
end
