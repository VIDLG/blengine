# `tests/consumers/flutter-bleng`

Formal Flutter RF consumer workbench consuming `flutter_bleng` across **Android**, **iOS**, and **macOS**.

## Architecture

- Consumes only `integrations/flutter-bleng` (zero dependency on `examples/` or Rust crates).
- Implements the pinned machine surface (`run-status`, `action-ledger`, and canonical IDs guarded against `frontends/scene-contract/` by `tools/tests/rf/test_workbench_ids.py`).
- Runs the standard in-process file-IPC scene watcher (`bleng-scene.json`, `handoff/<seq>-<action>.req/.ack`, `bleng-scene-receipt-<run_id>.json`) over `dart:io` with atomic `.tmp -> rename` writes.
- Drives offline software gates via `flutter test`, R8 minification audits via `tools.platform.android.minified_seam`, and managed real-device RF gates via `python -m tools.rf {scene,sequence} --surface flutter --platform {android,ios}`.
