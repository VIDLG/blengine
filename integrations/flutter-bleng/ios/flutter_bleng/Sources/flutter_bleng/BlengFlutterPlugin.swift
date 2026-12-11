import CBlengFfiAnchor
import Darwin
import Flutter
import Foundation
import MachO

/// Thin lifecycle-only iOS plugin for `flutter_bleng`.
///
/// All BLE commands, GATT I/O, and observations cross directly from Dart to the statically linked
/// `BlengFfi` image via `dart:ffi`. This plugin only tracks owner-retention tokens
/// (`bleng_central_retain` / `bleng_central_retire`) so engine detachment retires live owners.
public final class BlengFlutterPlugin: NSObject, FlutterPlugin {
  private static let channelName = "dev.blengine.flutter/lifecycle"

  private typealias RetainFn = @convention(c) (UInt64) -> Int64
  private typealias RetireFn = @convention(c) (Int64) -> Int32

  private let lock = NSLock()
  private var retainedTokens: [UInt64: Int64] = [:]
  private var detached = false

  private static var anchoredSymbolCount: Int = 0

  public static func register(with registrar: FlutterPluginRegistrar) {
    var count: Int = 0
    _ = bleng_flutter_ffi_anchor(&count)
    anchoredSymbolCount = count
    let channel = FlutterMethodChannel(name: channelName, binaryMessenger: registrar.messenger())
    let instance = BlengFlutterPlugin()
    registrar.addMethodCallDelegate(instance, channel: channel)
  }

  public func detachFromEngine(for registrar: FlutterPluginRegistrar) {
    retireOwned(reason: "detach", async: false)
  }

  deinit {
    retireOwned(reason: "deinit", async: false)
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "ensureReady":
      lock.lock()
      let ready = !detached && Self.resolveSymbols() != nil
      lock.unlock()
      result(ready)
    case "hold":
      let args = call.arguments as? [String: Any]
      let ownerId = args?["ownerId"] as? String ?? ""
      result(hold(ownerId: ownerId))
    case "retire":
      let args = call.arguments as? [String: Any]
      let ownerId = args?["ownerId"] as? String ?? ""
      retire(ownerId: ownerId) {
        DispatchQueue.main.async {
          result(nil)
        }
      }
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func parseOwnerId(_ text: String) -> UInt64? {
    guard !text.isEmpty, text.unicodeScalars.allSatisfy({ $0 >= "0" && $0 <= "9" }) else {
      return nil
    }
    guard let parsed = UInt64(text, radix: 10), parsed != 0 else {
      return nil
    }
    return parsed
  }

  private func hold(ownerId: String) -> Bool {
    guard let raw = parseOwnerId(ownerId), let symbols = Self.resolveSymbols() else {
      return false
    }
    let token = symbols.retain(raw)
    guard token > 0 else {
      return false
    }
    lock.lock()
    let shouldRetireImmediately = detached
    var supersededToken: Int64?
    if !shouldRetireImmediately {
      supersededToken = retainedTokens.updateValue(token, forKey: raw)
    }
    lock.unlock()
    if let previous = supersededToken, previous > 0, previous != token {
      _ = symbols.retire(previous)
    }
    if shouldRetireImmediately {
      _ = symbols.retire(token)
      return false
    }
    return true
  }

  private func retire(ownerId: String, completion: @escaping () -> Void) {
    var tokens: [Int64] = []
    lock.lock()
    if ownerId.isEmpty {
      tokens = Array(retainedTokens.values)
      retainedTokens.removeAll()
    } else if let raw = parseOwnerId(ownerId), let token = retainedTokens.removeValue(forKey: raw) {
      tokens = [token]
    }
    lock.unlock()
    let activeTokens = tokens.filter { $0 > 0 }
    guard !activeTokens.isEmpty, let symbols = Self.resolveSymbols() else {
      completion()
      return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      for token in activeTokens {
        _ = symbols.retire(token)
      }
      completion()
    }
  }

  private func retireOwned(reason _: String, async: Bool) {
    lock.lock()
    detached = true
    let tokens = Array(retainedTokens.values)
    retainedTokens.removeAll()
    lock.unlock()
    guard !tokens.isEmpty, let symbols = Self.resolveSymbols() else {
      return
    }
    for token in tokens where token > 0 {
      if async {
        DispatchQueue.global(qos: .userInitiated).async {
          _ = symbols.retire(token)
        }
      } else {
        _ = symbols.retire(token)
      }
    }
  }

  private static let symbolLock = NSLock()
  private static var cachedSymbols: (retain: RetainFn, retire: RetireFn)?

  private static func resolveSymbols() -> (retain: RetainFn, retire: RetireFn)? {
    symbolLock.lock()
    if let existing = cachedSymbols {
      symbolLock.unlock()
      return existing
    }
    symbolLock.unlock()

    // Darwin defines RTLD_DEFAULT as ((void *) -2).
    var resolved = lookupPair(in: UnsafeMutableRawPointer(bitPattern: -2))
    if resolved == nil {
      let count = _dyld_image_count()
      for index in 0..<count {
        guard let cName = _dyld_get_image_name(index) else { continue }
        let name = String(cString: cName)
        guard name.contains("bleng_ffi") || name.contains("BlengFfi") else { continue }
        if let handle = dlopen(cName, RTLD_LAZY | RTLD_NOLOAD) {
          let pair = lookupPair(in: handle)
          dlclose(handle)
          if let pair = pair {
            resolved = pair
            break
          }
        }
      }
    }
    if let found = resolved {
      symbolLock.lock()
      cachedSymbols = found
      symbolLock.unlock()
    }
    return resolved
  }

  private static func lookupPair(in handle: UnsafeMutableRawPointer?) -> (retain: RetainFn, retire: RetireFn)? {
    guard
      let retainSym = dlsym(handle, "bleng_central_retain"),
      let retireSym = dlsym(handle, "bleng_central_retire")
    else {
      return nil
    }
    let retain = unsafeBitCast(retainSym, to: RetainFn.self)
    let retire = unsafeBitCast(retireSym, to: RetireFn.self)
    return (retain, retire)
  }
}
