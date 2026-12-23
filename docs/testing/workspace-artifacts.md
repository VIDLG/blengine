# Local generated-artifact retention (`.work/`)

[English](workspace-artifacts.md) · [简体中文](workspace-artifacts.zh-CN.md)

BLEngine keeps build caches, staged native binaries, and hardware evidence bundles out of Git under
`.work/`, governed by one declarative table in [`tools/clean_work.py`](../../tools/clean_work.py).
Ordinary `build`, `test`, RF, and packaging recipes never prune `.work/` automatically so a failed
hardware run never loses its logs.

```mermaid
flowchart TD
    Entry[".work/ directory"] --> Cited{"Cited in reports?"}
    Cited -->|"Yes"| Keep["Protected by default"]
    Cited -->|"No"| Kind{"clean_work.py policy"}
    Kind -->|"run-window"| Win["Keep newest N runs"]
    Kind -->|"retired whole"| Ret["Remove retired root"]
    Kind -->|"active cache"| Cache["Kept unless opt-in"]
    Kind -->|"orphan"| Orph["Flagged by dev::work-audit"]
```

## Active roots and retention policy

| Location | Contents | Policy |
|---|---|---|
| `.work/{rn-managed,flutter-android-managed,flutter-ios-managed,android-native-sequence,ios-native-sequence,...}/*` | Sealed RF scene and sequence run directories | `run-window`: keep newest `keep_runs` (default `1`), plus any run ID cited in authored Markdown reports |
| `.work/staged/{android-bleng-maven,apple-bleng}` | Staged native AAR & Apple SwiftPM XCFramework inputs | Active build cache; never removed by default `dev::work-clean` |
| `.work/{ubrn-port,uniffi-dart-port}` | Compiled `VIDLG/uniffi-bindgen-react-native` and `VIDLG/uniffi-dart` CLIs | Active maintainer toolchains; preserved across `dev::work-clean` |
| `.work/cargo-target` | Rust build cache (`debug`, `release`, `apple`, `tauri-apple`, `bleng-ffi-*`) | Preserved by default; opt-in via `--include-cargo-target` |
| `.work/logs` | Quiet build and test logs (`run_quiet.py`) | Preserved by default; opt-in via `--include-logs` |
| `tests/consumers/react-native-bleng/{node_modules,ios/Pods,ios/build,android/app/build}` | Formal RN host dependencies and build trees | Preserved by default; opt-in via `--include-formal-host-generated` |
| `.pixi/` | Pixi environments and conda/PyPI caches | Managed solely by `pixi clean`, never touched by `clean_work.py` |

## Commands

```sh
pixi run just dev::work-audit                                        # summarize active allowlisted .work/ roots vs unreferenced orphans
pixi run just dev::work-report                                       # dry-run: list reclaimable paths and sizes without deleting anything
pixi run just dev::work-clean                                        # prune old run windows (retaining 1 newest + cited runs) and retired roots
pixi run just dev::work-clean --include-orphans                      # also remove unreferenced top-level .work/ orphan directories/files
pixi run just dev::work-clean --include-archive-local --include-cargo-target  # also remove .work/archive-local and the .work/cargo-target Rust cache
```
