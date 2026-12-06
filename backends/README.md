# `backends/` — platform and simulated BLE backends

Every backend implements [`bleng_core::BleBackend`](../crates/bleng-core/src/backend.rs) using the
shared primitives in [`crates/bleng-backend-kit`](../crates/bleng-backend-kit/README.md). No backend
owns a Tokio runtime, client protocol, or framework adapter; `tools/tests/test_layering.py` enforces
that `backends/*` depend strictly on `bleng-core` and `bleng-backend-kit`.

| Directory | Crate | Target | Role |
|---|---|---|---|
| [`apple/`](apple/README.md) | `bleng-backend-apple` | macOS + iOS | Production CoreBluetooth backend via `objc2` |
| [`android/`](android/README.md) | `bleng-backend-android` | Android | Production Android BLE backend behind `dev.blengine.bleng.rust.BlengSeam` |
| [`in-memory/`](in-memory/README.md) | `bleng-backend-in-memory` | Host / Any | Deterministic simulated radio (`FakeBackend`) for offline gates and simulator lanes |
