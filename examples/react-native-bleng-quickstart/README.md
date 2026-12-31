# `examples/react-native-bleng-quickstart` — React Native quickstart screen

[English](README.md) · [简体中文](README.zh-CN.md)

Minimal reference screen for [`@blengine/react-native-bleng`](../../integrations/react-native-bleng/README.md):
**scan → connect → discover GATT → read → subscribe → disconnect → close**, written in the exact
idiomatic shape documented in [`API.md`](../../integrations/react-native-bleng/API.md) without
custom retry, caching, or auto-reconnect policy.

## Five patterns this sample demonstrates

1. **Capabilities are not React render state**: `central`, the scan cursor, `connection`, and
   `subscription` live inside the imperative `src/screen.ts` closure; React state holds only plain
   rendered observations so re-renders never duplicate or drop native handles.
2. **Two clean async shapes**: pull lanes use `nextEvent(ms)` / `awaitEnd(ms)` (single pending
   pull); single-shot operations return `BlengOperation<T>` (`await op.wait(ms)` directly, or
   `await run(op, { timeoutMs, signal })` when binding an `AbortSignal`).
3. **Branch on `error.code`, never on `message`**: `isBlengTimeout(error)` (`'bleng.timeout'`) on
   `nextEvent` / `awaitEnd` simply means a quiet observation window; all other codes represent
   actionable failures.
4. **Explicit cancel and close**: cancellation returns a request receipt (`CancelOutcome`), never a
   state rollback; `central.close()` retires observation and drains the owner rather than replacing
   `beginDisconnect()`.
5. **React Compiler clean**: imperative `try/catch` orchestration stays in `src/screen.ts` plain
   functions while `src/App.tsx` stays pure render + wiring so `babel-plugin-react-compiler`
   optimizes every component without silent bail-outs.

## Reference screen layout (bring your own RN host shell)

This directory contains **only TypeScript/JavaScript** and no `ios/` or `android/` template.
`src/App.tsx` uses the [shared React Strict DOM UI](../../frontends/workbench-ui/README.md) for
scan/link status, recent sightings, actions, GATT services and received values. Each Connect
callback captures the actual advertisement. `src/screen.ts` still owns the JSI central, handles,
pull loops and cleanup; the screen does not open a WebView or a socket.

When moving this screen to an RN shell, include the shared UI source and adjust its relative
import and Metro watch path. Resolve React, `react-strict-dom@0.0.55`, `@babel/runtime` and
`@ubjs/core` from the shell. Keep the native RSD preset and React Compiler plugin in
`babel.config.js`. This checkout also supports `npm ci --ignore-scripts`, `npm run typecheck`
and `npm run compile` in this directory using `package-lock.json`.

## Automated verification

```sh
# Reuses the formal consumer's installed toolchain without a duplicate node_modules tree:
pixi run just react-native::quickstart-typecheck   # TypeScript contract check
pixi run just react-native::quickstart-compile     # native RSD + React Compiler, including shared sources
```
