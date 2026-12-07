import Flutter
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private static let nativeProcessIdentity = FormalNativeProcessIdentity()

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    do {
      try Self.nativeProcessIdentity.start(
        arguments: ProcessInfo.processInfo.arguments,
        documents: try FileManager.default.url(
          for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: false
        )
      )
    } catch {
      NSLog("BLEngine Flutter formal native identity startup rejected.")
      return false
    }
    application.isIdleTimerDisabled = true
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    let channel = FlutterMethodChannel(
      name: "dev.blengine.flutter_host/scene_dir",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    )
    channel.setMethodCallHandler { call, result in
      if call.method == "getSceneDir" {
        let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
        result(url?.path)
      } else {
        result(FlutterMethodNotImplemented)
      }
    }
  }
}
