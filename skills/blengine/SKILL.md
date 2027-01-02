---
name: blengine
description: Integrate BLEngine cross-platform BLE central SDKs (`@blengine/react-native`, `@blengine/tauri`, `flutter_bleng`, `BlengFfiNative` SwiftPM XCFramework, `dev.blengine:bleng` Android Maven AAR, and `bleng-desktop` CLI/MCP).
---

# BLEngine Downstream Integration Guide

BLEngine provides one deterministic Rust BLE central runtime across React Native, Tauri 2, Flutter, and macOS CLI/MCP.

## Packages & Channels

| Surface | Package / Artifact | Notes |
| --- | --- | --- |
| React Native (iOS / Android) | `@blengine/react-native` (`bleng-react-native-<v>.tgz`) | Precompiled ESM `dist/` + `.d.ts`, optional React hooks at `@blengine/react-native/react`, SwiftPM-only (no CocoaPods), Android `dev.blengine:bleng` |
| Tauri 2 (Desktop / Mobile) | `@blengine/tauri` (`bleng-tauri-<v>.tgz`) + `tauri-plugin-bleng` | Unified `BlengCentral` at root; low-level IPC commands at `@blengine/tauri/commands` |
| Flutter (iOS / macOS / Android) | `flutter_bleng` (`flutter_bleng-<v>.tar.gz`) | SwiftPM-only (`BlengFfiNative`) + Android `dev.blengine:bleng` |
| Apple Native Binary | `BlengFfiNative-<v>.xcframework.zip` | Pure UniFFI C ABI XCFramework (iOS + Simulator + macOS) |
| Android Native Binary | `bleng-android-maven-<v>.tar.gz` | Local Maven repo publishing `dev.blengine:bleng:<v>` |
| Desktop CLI / MCP | `bleng-desktop-<v>-macos-arm64.tar.gz` | Standalone Apple Silicon CLI + MCP stdio server |

## Mental Model (Three Shapes, One Contract)

Every surface shares the same contract:

1. **Operation (`BlengOperation<T>`)**: `begin*()` submits immediately; `wait(timeoutMs?)` consumes the single terminal result; `cancel()` requests cancellation (never local rollback). Dropping a promise never cancels native work.
2. **Pull Lane (`BlengScan`, `BlengSubscription`, `BlengAdapterObservation`, `BlengCompanionPresence`)**: bounded, fail-closed cursor pulled via `nextEvent(timeoutMs?)` or `for await (const ev of lane.events())`. Exiting a loop or calling `detach()` stops local observation only; call `beginStop()` / `beginDisable()` to stop the radio/subscription.
3. **Retained End (`connection.awaitEnd()`, `session.awaitInvalidated()`)**: terminal facts are retained and readable even after the link ends.

## Cross-Platform TypeScript Usage (Identical on RN & Tauri)

```ts
import {
  BLENG_ERROR_CODES,
  createBlengCentral,
  failureReason,
  isBlengError,
  isBlengTimeout,
  run,
  watchEnd,
} from "@blengine/tauri"; // or "@blengine/react-native"

const central = createBlengCentral();
await central.initialize();
try {
  const scan = central.beginScan({ serviceUuids: ["0000180d-0000-1000-8000-00805f9b34fb"] });
  await scan.waitUntilStarted(5_000);
  let event;
  try {
    event = await scan.nextEvent(10_000);
  } finally {
    await run(scan.beginStop(), { timeoutMs: 5_000 }).catch(() => undefined);
    scan.detach();
  }
  if (event.kind === "advertisement") {
    const conn = await run(event.advertisement.peripheral.beginConnect(), { timeoutMs: 10_000 });
    const stopWatch = watchEnd(conn, (ended) => console.log("ended:", ended.reason));
    try {
      const gatt = await run(conn.beginDiscoverGatt(), { timeoutMs: 10_000 });
      console.log("discovered services:", gatt.services.length);
    } finally {
      stopWatch();
      await run(conn.beginDisconnect(), { timeoutMs: 5_000 }).catch(() => undefined);
    }
  }
} catch (error) {
  if (isBlengError(error) && !isBlengTimeout(error)) {
    if (error.code === BLENG_ERROR_CODES.PERMISSION) {
      // Branch strictly on `error.code`, never `error.message` or `error.reason`.
    }
    console.error(error.code, failureReason(error));
  }
  throw error;
} finally {
  // On Tauri: `central.close()` invokes `plugin:bleng|shutdown`, which requires `bleng:allow-shutdown`
  // (or `bleng:admin`) in Tauri capabilities and irreversibly retires the process-wide Rust owner.
  // Call it only on app shutdown (or let the Rust `RunEvent::Exit` hook call `tauri_plugin_bleng::shutdown`).
  await central.close();
}
```

## Key Integration Rules

- **Control flow**: Always branch on `error.code` (typed `BlengErrorCode`, verified constants in `BLENG_ERROR_CODES`, e.g. `BLENG_ERROR_CODES.PERMISSION` = `'bleng.operation.permission'`, `BLENG_ERROR_CODES.GATT_NOT_READY` = `'bleng.not_ready.gatt_not_ready'`, `BLENG_ERROR_CODES.NOT_SUPPORTED` = `'bleng.dispatch_rejected.not_supported'`), never on `error.message` or `error.reason`.
- **Single-pending-pull**: Never call two concurrent `nextEvent()` on the same lane (`delivery.pull_busy`); use `shareLane(lane)` to fan out to multiple UI subscribers.
- **Explicit disposal**: Supports `using scan = central.beginScan(...)` and `await using central = createBlengCentral()` via `Symbol.dispose` / `Symbol.asyncDispose` (with `Symbol.for` fallback for downleveled TypeScript `using` on Hermes and WKWebView).
- **React Native React hooks**: Import `BlengProvider` and `useBlengCentral` from `@blengine/react-native/react` (root `@blengine/react-native` has zero runtime dependency on `react`).
- **Tauri lifecycle & low-level commands**: On Tauri, `bleng:default` excludes `shutdown` (opt in via `bleng:allow-shutdown` or `bleng:admin`, and note that shutting down retires the single process-wide owner). For Tauri-specific `checkPermissions`, `requestPermissions`, `status`, or raw string-handle commands, import from `@blengine/tauri/commands`.
- **Apple delivery**: SwiftPM only; never integrate via CocoaPods.
