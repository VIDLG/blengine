# nrftest identity, lifecycle and fault replay, 2026-12-15

The reviewed local `nrftest` 0.2.0 candidate has SHA-256
`61faba3249a598ca6c602d3797cfbf564ad700e90010de25179de531be51beec`.
Rebuilding from the non-ignored working tree in a separate directory produced the same wheel.
Its 83 source files and 14 bundled inputs matched the checkout byte for byte. All 102 wheel
entries matched `RECORD`. The core smoke test loaded the public exports with `pyserial` alone.
The full smoke test also covered the CLI, firmware and setup extras.

BLEngine checked the pin before installation and checked the installed files in `default`,
`android`, `jvm` and `apple-ci`. The A/B profiles and contracts matched the frozen copies.
An independent temporary checkout containing `pixi.toml`, `pixi.lock`, the wheel and
`tools/fixture_runtime.py` passed locked installation and a cold SDK import using local caches.

## Firmware and host checks

`nrftest` passed `just verify dist-check` on macOS. The offline suite passed 1,390 tests,
with one Windows-only DTC test skipped. All three separate read-only `just test-hardware`
checks passed. BLEngine passed `just test::tools-fixture` (1,664 tests) and `just verify`.

After the radio runs, the locked upstream and managed Nordic tools passed verification.
Fresh `nrf52840dk` builds for A and B exported contracts that matched the reviewed inputs
under `--policy multifunction-v2 --check`. A new `pca10059` build was packaged twice through
both Nordic stages. The normalized ZIPs were byte-identical (398,790 bytes, SHA-256
`b3669e1fcc02f5836382a546b27ffe977d0f90cd9c211e000572ea57754d0c5d`). These checks covered
builds and package validation only. The radio runs used the existing installed DK images.

## Physical runs

The two configured DKs passed read-only identity checks against the new wheel. Android used
DK-A and iOS used DK-B. The existing APK and App bytes were checked against the digests in the
[previous candidate report](2026-12-15-nrftest-wheel-fault-replay.md). The hosts ran each
surface on both phones concurrently with fresh leases. Android root access was scoped to the
test host's permissions and scene IPC. No firmware flash, hardware reset or radio toggle was used.

Each row ran `cancellation`, `write-reject`, `ccc-enable-reject` and `ccc-disable-reject` via
`python -m tools.rf sequence`. Local results are under `.work/<lane>/identity-model-<attempt>/`.
The final column identifies the unchanged host candidate by its SHA-256 prefix.

| Lane | Attempt | Session | Host digest |
|---|---|---|---|
| `android-native-sequence` | `1128c759-9282-44cf-894b-5927ad6f7dca` | `2c7890b0-a468-4f01-9a41-5b3fde509359` | `81757b1faf33` |
| `ios-native-sequence` | `d611db0c-92fa-4707-9e78-268681319cfa` | `ee7d4234-8fc1-45c3-b05b-fa1e4379203a` | `c98bd56c7dec` |
| `flutter-android-managed` | `c599bab5-0ae6-4ebf-8498-72fe6d244680` | `51428824-1ec9-4aa0-9030-643dcd811ffe` | `c8c6758c2c29` |
| `flutter-ios-managed` | `e04d052f-99cd-4325-b3be-807825c12bff` | `10873715-7263-43ef-91b5-bda152b20afb` | `41c447c343b1` |
| `tauri-android-managed` | `79bf0bd9-d5dd-4907-83b0-4be5f80bcd32` | `4675144a-9c5c-4a1c-aba4-a04c1d45bc9a` | `4feb1e1ec2ae` |
| `tauri-ios-managed` | `379a9615-84b9-4207-ab08-dac5c081e7d6` | `cdc4ed4b-8be0-4cfc-b2a1-dba5b449ac38` | `1d2d6a940b58` |

## Independent replay

A fresh process entered `rf_runtime()` before importing the SDK. `verify_ios_session()` and
`verify_android_session()` accepted all six complete sessions. `verify_scan_bundle()` also
accepted all 24 individual scenes with their session roots and current wheel digest. The six
release receipts reported `released`, and every scene had empty cleanup errors. Both DK leases
could be reacquired and released after the runs.

`read_historical_scan_bundle()` inventoried the previous 24 successful scenes. Ordinary replay
of the previous cancellation bundle in each of the six lanes rejected its old wheel digest.
Only the four named fault scenarios are covered by these runs. The remaining scenarios,
long-duration stability and ABI freeze are outside this result.
