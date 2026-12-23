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
  private let retireGroup = DispatchGroup()
  private weak var channel: FlutterMethodChannel?
  private var retainedTokens: [UInt64: Int64] = [:]
  private var activeIsolateSession: String?
  private var activeRetirements = 0
  private var pendingReadyResults: [FlutterResult] = []
  private var detached = false

  private static var anchoredSymbolCount: Int = 0

  public static func register(with registrar: FlutterPluginRegistrar) {
    var count: Int = 0
    _ = bleng_flutter_ffi_anchor(&count)
    anchoredSymbolCount = count
    let channel = FlutterMethodChannel(name: channelName, binaryMessenger: registrar.messenger())
    let instance = BlengFlutterPlugin()
    instance.channel = channel
    registrar.addMethodCallDelegate(instance, channel: channel)
  }

  public func detachFromEngine(for registrar: FlutterPluginRegistrar) {
    retireOwned(reason: "detach")
  }

  deinit {
    retireOwned(reason: "deinit")
  }

  private func finishTrackedRetire() {
    lock.lock()
    if activeRetirements > 0 {
      activeRetirements -= 1
    }
    let waiters: [FlutterResult]
    if activeRetirements == 0 {
      waiters = pendingReadyResults
      pendingReadyResults.removeAll()
    } else {
      waiters = []
    }
    lock.unlock()
    if !waiters.isEmpty {
      DispatchQueue.main.async {
        self.lock.lock()
        let stillReady = !self.detached && Self.resolveSymbols() != nil
        self.lock.unlock()
        for waiter in waiters {
          waiter(stillReady)
        }
      }
    }
  }

  /// Dispatches one pre-entered `retireGroup` token retirement onto a background queue.
  /// Callers must call `retireGroup.enter()` while holding `lock` before invoking this helper so
  /// `retireOwned()` can never bypass the teardown barrier.
  private func enqueueTrackedRetire(
    token: Int64,
    symbols: (retain: RetainFn, retire: RetireFn),
    callGroup: DispatchGroup? = nil
  ) {
    let group = retireGroup
    callGroup?.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      _ = symbols.retire(token)
      callGroup?.leave()
      self.finishTrackedRetire()
      group.leave()
      // Keep `self` alive until after `group.leave()` so ARC lifetime shortening in Release
      // builds can never trigger `deinit -> retireOwned()` on this worker before balancing `group`.
      withExtendedLifetime(self) {}
    }
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "ensureReady":
      let args = call.arguments as? [String: Any]
      let isolateSession = args?["isolateSession"] as? String
      var staleTokens: [Int64] = []
      var replyNow: Bool?
      let symbols = Self.resolveSymbols()
      lock.lock()
      if detached {
        replyNow = false
      } else {
        if let session = isolateSession, !session.isEmpty {
          let previous = activeIsolateSession
          activeIsolateSession = session
          if let prev = previous, prev != session {
            staleTokens = Array(retainedTokens.values).filter { $0 > 0 }
            retainedTokens.removeAll()
          }
        }
        if !staleTokens.isEmpty {
          if symbols != nil {
            activeRetirements += staleTokens.count
            for _ in staleTokens {
              retireGroup.enter()
            }
            pendingReadyResults.append(result)
          } else {
            replyNow = false
          }
        } else if activeRetirements > 0 {
          pendingReadyResults.append(result)
        } else {
          replyNow = symbols != nil
        }
      }
      lock.unlock()
      if let immediate = replyNow {
        result(immediate)
      } else if !staleTokens.isEmpty, let symbols = symbols {
        for token in staleTokens {
          enqueueTrackedRetire(token: token, symbols: symbols)
        }
      }
    case "hold":
      let args = call.arguments as? [String: Any]
      let ownerId = args?["ownerId"] as? String ?? ""
      let isolateSession = args?["isolateSession"] as? String
      result(hold(ownerId: ownerId, isolateSession: isolateSession))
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

  private func hold(ownerId: String, isolateSession: String? = nil) -> Bool {
    guard let raw = parseOwnerId(ownerId), let symbols = Self.resolveSymbols() else {
      return false
    }
    var supersededToken: Int64?
    lock.lock()
    let staleSession: Bool
    if let session = isolateSession, !session.isEmpty,
       let active = activeIsolateSession, active != session {
      staleSession = true
    } else {
      staleSession = false
    }
    if detached || staleSession {
      lock.unlock()
      return false
    }
    // Non-blocking O(1) Rust map lookup + Arc clone; never block the main thread on `retire`.
    let token = symbols.retain(raw)
    guard token > 0 else {
      lock.unlock()
      return false
    }
    if let session = isolateSession, !session.isEmpty, activeIsolateSession == nil {
      activeIsolateSession = session
    }
    if let previous = retainedTokens.updateValue(token, forKey: raw), previous > 0, previous != token {
      supersededToken = previous
      activeRetirements += 1
      retireGroup.enter()
    }
    lock.unlock()
    if let previous = supersededToken {
      enqueueTrackedRetire(token: previous, symbols: symbols)
    }
    return true
  }

  private func retire(ownerId: String, completion: @escaping () -> Void) {
    let symbols = Self.resolveSymbols()
    var activeTokens: [Int64] = []
    lock.lock()
    let drained: [Int64]
    if ownerId.isEmpty {
      drained = Array(retainedTokens.values)
      retainedTokens.removeAll()
    } else if let raw = parseOwnerId(ownerId), let token = retainedTokens.removeValue(forKey: raw) {
      drained = [token]
    } else {
      drained = []
    }
    activeTokens = drained.filter { $0 > 0 }
    if !activeTokens.isEmpty, symbols != nil {
      activeRetirements += activeTokens.count
      for _ in activeTokens {
        retireGroup.enter()
      }
    }
    lock.unlock()
    guard !activeTokens.isEmpty, let symbols = symbols else {
      completion()
      return
    }
    let callGroup = DispatchGroup()
    for token in activeTokens {
      enqueueTrackedRetire(token: token, symbols: symbols, callGroup: callGroup)
    }
    callGroup.notify(queue: DispatchQueue.global(qos: .userInitiated), execute: completion)
  }

  private func retireOwned(reason _: String) {
    let symbols = Self.resolveSymbols()
    lock.lock()
    if detached {
      lock.unlock()
      return
    }
    detached = true
    let activeChannel = channel
    channel = nil
    activeIsolateSession = nil
    let activeTokens = Array(retainedTokens.values).filter { $0 > 0 }
    retainedTokens.removeAll()
    let abandonedWaiters = pendingReadyResults
    pendingReadyResults.removeAll()
    if !activeTokens.isEmpty, symbols != nil {
      for _ in activeTokens {
        retireGroup.enter()
      }
    }
    lock.unlock()
    if let activeChannel = activeChannel {
      if Thread.isMainThread {
        activeChannel.setMethodCallHandler(nil)
      } else {
        DispatchQueue.main.async {
          activeChannel.setMethodCallHandler(nil)
        }
      }
    }
    if !abandonedWaiters.isEmpty {
      DispatchQueue.main.async {
        for waiter in abandonedWaiters {
          waiter(false)
        }
      }
    }
    if !activeTokens.isEmpty, let symbols = symbols {
      // Never capture `self` in blocks dispatched from `deinit`.
      let group = retireGroup
      for token in activeTokens {
        DispatchQueue.global(qos: .userInitiated).async {
          _ = symbols.retire(token)
          group.leave()
        }
      }
    }
    _ = retireGroup.wait(timeout: .now() + .seconds(12))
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
