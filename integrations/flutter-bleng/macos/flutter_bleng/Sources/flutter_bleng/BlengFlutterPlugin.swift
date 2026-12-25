import CBlengFfiAnchor
#if os(iOS)
import Flutter
#elseif os(macOS)
import FlutterMacOS
#endif
import Foundation

/// Thin lifecycle-only Apple plugin for `flutter_bleng` (shared identically by iOS and macOS).
///
/// All BLE commands, GATT I/O, and observations cross directly from Dart to the statically linked
/// `BlengFfiNative` image via `dart:ffi`. This plugin only tracks owner-retention tokens
/// (`bleng_central_retain` / `bleng_central_retire`) so Hot Restart and engine detachment retire
/// live native owners cleanly.
// On macOS, `FlutterMacOS.FlutterPlugin` already inherits `FlutterAppLifecycleDelegate`.
public final class BlengFlutterPlugin: NSObject, FlutterPlugin {
  private static let channelName = "dev.blengine.flutter/lifecycle"

  private let lock = NSLock()
  private let retireGroup = DispatchGroup()
  private weak var channel: FlutterMethodChannel?
  private var retainedTokens: [UInt64: Int64] = [:]
  private var activeIsolateSession: String?
  private var activeRetirements = 0
  private var pendingReadyResults: [FlutterResult] = []
  private var detached = false

  public static func register(with registrar: FlutterPluginRegistrar) {
    _ = bleng_flutter_ffi_anchor(nil)
    #if os(iOS)
    let messenger = registrar.messenger()
    #elseif os(macOS)
    let messenger = registrar.messenger
    #endif
    let channel = FlutterMethodChannel(name: channelName, binaryMessenger: messenger)
    let instance = BlengFlutterPlugin()
    instance.channel = channel
    registrar.addMethodCallDelegate(instance, channel: channel)
    #if os(iOS)
    registrar.publish(instance)
    #elseif os(macOS)
    registrar.addApplicationDelegate(instance)
    #endif
  }

  #if os(iOS)
  public func detachFromEngine(for registrar: FlutterPluginRegistrar) {
    retireOwned()
  }
  #elseif os(macOS)
  public func handleWillTerminate(_ notification: Notification) {
    retireOwned()
  }
  #endif

  deinit {
    retireOwned()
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
        let stillReady = !self.detached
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
    callGroup: DispatchGroup? = nil
  ) {
    let group = retireGroup
    callGroup?.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      _ = bleng_central_retire(token)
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
          activeRetirements += staleTokens.count
          for _ in staleTokens {
            retireGroup.enter()
          }
          pendingReadyResults.append(result)
        } else if activeRetirements > 0 {
          pendingReadyResults.append(result)
        } else {
          replyNow = true
        }
      }
      lock.unlock()
      if let immediate = replyNow {
        result(immediate)
      } else if !staleTokens.isEmpty {
        for token in staleTokens {
          enqueueTrackedRetire(token: token)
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
    guard let raw = parseOwnerId(ownerId) else {
      return false
    }
    var supersededToken: Int64?
    var staleTrackedToken: Int64?
    var detachedLateToken: Int64?
    lock.lock()
    let isDetached = detached
    let staleSession: Bool
    if let session = isolateSession, !session.isEmpty,
       let active = activeIsolateSession, active != session {
      staleSession = true
    } else {
      staleSession = false
    }
    if isDetached || staleSession {
      // Retain and immediately retire off-thread so a Hot Restart race where an old isolate's
      // `hold` arrives after `ensureReady(newSession)` or detach cannot leak the process lease.
      let lateToken = bleng_central_retain(raw)
      if lateToken > 0 {
        if isDetached {
          detachedLateToken = lateToken
        } else {
          staleTrackedToken = lateToken
          activeRetirements += 1
          retireGroup.enter()
        }
      }
      lock.unlock()
      if let token = staleTrackedToken {
        enqueueTrackedRetire(token: token)
      } else if let token = detachedLateToken {
        DispatchQueue.global(qos: .userInitiated).async {
          _ = bleng_central_retire(token)
        }
      }
      return false
    }
    // Non-blocking O(1) Rust map lookup + Arc clone; never block the main thread on `retire`.
    let token = bleng_central_retain(raw)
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
      enqueueTrackedRetire(token: previous)
    }
    return true
  }

  private func retire(ownerId: String, completion: @escaping () -> Void) {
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
    if !activeTokens.isEmpty {
      activeRetirements += activeTokens.count
      for _ in activeTokens {
        retireGroup.enter()
      }
    }
    lock.unlock()
    guard !activeTokens.isEmpty else {
      completion()
      return
    }
    let callGroup = DispatchGroup()
    for token in activeTokens {
      enqueueTrackedRetire(token: token, callGroup: callGroup)
    }
    callGroup.notify(queue: DispatchQueue.global(qos: .userInitiated), execute: completion)
  }

  private func retireOwned() {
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
    if !activeTokens.isEmpty {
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
    if !activeTokens.isEmpty {
      // Never capture `self` in blocks dispatched from `deinit`.
      let group = retireGroup
      for token in activeTokens {
        DispatchQueue.global(qos: .userInitiated).async {
          _ = bleng_central_retire(token)
          group.leave()
        }
      }
    }
    _ = retireGroup.wait(timeout: .now() + .seconds(12))
  }
}
