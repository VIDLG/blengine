# React Native Tooling (`tools/react_native/`)

[English](README.md) · [简体中文](README.zh-CN.md)

This package contains **only React Native-specific** host build, SwiftPM/autolinking,
quickstart compile/typecheck, and Android engine-reload helpers.

Shared cross-surface infrastructure lives in dedicated layered packages (enforced by
`tools/tests/test_layout.py`):

- `tools/io/` — atomic JSON, hashing, bounded capture/evidence I/O, and subprocess runners.
- `tools/scenes/` — declarative 18-scene mobile RF catalog, handoff/receipt vocabularies, and plan
  schema.
- `tools/platform/{android,ios}/` — device control, SDK/toolchain, radio leases, candidate owners,
  and shared host-app file IPC (`app_ipc.py`).
- `tools/rf/` — unified real-device single-protocol RF test engine (`python -m tools.rf
  {scene,sequence,probe} --surface {rn,tauri,flutter} --platform {ios,android}`, with
  `--tier quick|smoke|gate|full`), in-process scene drivers, 18-scene plan builders, and sealed v2
  evidence verifiers.
