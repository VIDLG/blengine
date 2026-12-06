# React Native Tooling (`tools/react_native/`)

This package contains **only React Native-specific** host build, CocoaPods/autolinking,
quickstart compile/typecheck, and Android engine-reload helpers.

Shared cross-surface infrastructure lives in dedicated layered packages (enforced by
`tools/tests/test_layout.py`):

- `tools/io/` — atomic JSON, hashing, bounded capture/evidence I/O, and subprocess runners.
- `tools/scenes/` — declarative 18-scene mobile RF catalog, handoff/receipt vocabularies, and plan
  schema.
- `tools/platform/{android,ios}/` — device control, SDK/toolchain, radio leases, candidate owners,
  and shared host-app file IPC (`app_ipc.py`).
- `tools/rf/` — unified 2×2 real-device RF test engine (`python -m tools.rf {scene,sequence}
  --surface {rn,tauri} --platform {ios,android}`, with `--tier smoke|gate|full`), in-process scene
  drivers, 18-scene plan builders, and sealed evidence verifiers.
