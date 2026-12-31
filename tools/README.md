# `tools/` — acyclic host orchestration, ABI guards, packaging, and RF runners

[English](README.md) · [简体中文](README.zh-CN.md)

Python and shell maintainer tooling invoked by `just` recipes (`pixi run just ...`). Live tooling
owns build orchestration, ABI parity/snapshot checks, artifact packaging, device leases, and the
unified mobile RF harness — **never** a second BLE backend or production runtime.

## Acyclic package architecture

`tools/tests/test_layout.py` mechanically enforces a strict directed acyclic graph (DAG) across the
Python subpackages:

```mermaid
flowchart TD
    Top["RN & Tauri Mobile"] --> Mid["rf / packaging"]

    Mid --> Base["scenes / platform / abi"]
    Base --> IO["io"]
```

| Subpackage / File | Responsibility |
|---|---|
| `tools/io/` | Atomic JSON writes, SHA-256 snapshotting (`evidence_io.py`), bounded process capture (`host_command.py`), and quiet progress logging (`run_quiet.py`). |
| `tools/scenes/` | Cross-language handoff/receipt spec loaders, 18-scene capability catalog (`catalog.py`), and static scene-plan schema validator (`plan_schema.py`). |
| `tools/platform/{android,ios}/` | ADB / Android SDK & CoreDevice / Xcode drivers, exclusive phone radio leases, R8 DEX seam verifier (`minified_seam.py`), candidate identity bindings, and atomic host↔app file IPC (`app_ipc.py`). |
| `tools/abi/` | 6-file public API snapshot checker (`snapshots.py`), mechanical RN / Tauri / Flutter API & error-code parity (`parity.py`), human-readable freeze inventory (`freeze_inventory.py`), closed-loop checklist (`closed_loop.py`), and upstream platform doc fetcher (`platform_docs.py`). |
| `tools/desktop/` | Content-addressed UI asset stamping (`assets.py`), macOS `.app` bundle inspection (`bundle.py`), and deterministic icon verification (`icon.py`). |
| `tools/rf/` | Unified real-device single-protocol RF harness (`python -m tools.rf {scene,sequence,probe} --surface {rn,tauri,flutter} --platform {android,ios}`), declarative 18-scene plan builder (`plans.py`), in-process scene driver (`inproc_driver.py`), nRF52840 sniffer helper, and offline v2 sealed-bundle verifier (`evidence.py`). |
| `tools/rf/observations/` | Pure per-scene facts, action ledgers and trace checks. Drivers own execution; observation modules never launch tools. |
| [`tools/rf/desktop_catalog.py`](rf/desktop_catalog.py) | Generates the scene and role catalog for [lab-enabled CLI builds](../apps/bleng-cli/README.md#lab-tools-source-build-only). Standard builds have no lab flags. The optional workspace verifier is `tools.rf.evidence --summary-json`, not a second MCP server. |
| `tools/packaging/` | Local deliverable builder and staleness/hygiene verifier for `dist/` (`npm` tarballs, Flutter `pub` archive, `dev.blengine:bleng` Maven repo, `BlengFfi` SwiftPM tree, macOS arm64 CLI, GitHub Release assets). |
| [`tools/react_native/`](react_native/README.md) | React Native-only SwiftPM staging/build driver, autolinking cache reset, quickstart Babel/React Compiler verification, and Android engine-reload runner. |
| `tools/tauri_mobile/` | Tauri Android/iOS mobile bootstrap and scene runners. |
| [`tools/ubrn/`](ubrn/README.md) | Pinned `VIDLG/uniffi-bindgen-react-native` (`0.32.2-vidlg.1`) builder and fork sync policy. |
| [`tools/uniffi-dart/`](uniffi-dart/README.md) | Pinned `VIDLG/uniffi-dart` (`0.32.2-vidlg.1`) builder and fork sync policy for `flutter_bleng`. |
| [`tools/tests/`](tests/README.md) | Hardware-free unit, layout, layering, packaging, ABI, and device-observed regression suite (`pixi run just test::tools`). |
| `clean_work.py`, `loc.py`, `local_config.py`, `check_mermaid.mjs` | `.work/` retention & orphan audit (`just dev::work-audit`), shipped source LOC counter (`just loc`), `blengine.local.toml` reader (`just dev::toolchain-paths`), and Mermaid syntax checker (`just docs-check-mermaid`). |
