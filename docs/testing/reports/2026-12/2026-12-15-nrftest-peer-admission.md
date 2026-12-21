# Fixture ownership and peer admission review, 2026-12-15

## Candidate

The `nrftest` 0.2.0 working tree produced wheel SHA-256
`cb12e9e18889ded56c8de058e6d886c210c91321734f7d938d7f9852b0d5a6b4`.
An independent build from non-ignored files produced identical bytes. All 98 package members
matched their source or asset files. All 103 archive entries matched the wheel `RECORD`.
BLEngine verified the pin before installation and compared the installed files in `default`,
`android`, `jvm` and `apple-ci`. A separate temporary directory containing just the two Pixi
files, the wheel and `tools/fixture_runtime.py` passed a locked installation with local caches
and a fresh SDK import. Both bundled profiles and contracts matched the frozen A/B inputs.

## Scope of the changes

The provider uses `FixtureSession.profile_plan` for provisioning and advertising. It checks
the request and snapshot bytes independently. `PeerTracker` accounts for GAP events that arrive
with ATT replies, including a disconnect followed by a new connection at the same address.
BLEngine now uses bounded fixture operations for desktop and mobile scenes. The old file-based
cancellation handshake had no live entry point. The mobile cancellation scene uses `PeerHold`.
The [ownership guide](../../../research/peripheral/peripheral-provider-ownership.md) describes
the repository boundary.

## Firmware and offline checks

- `nrftest` passed `pixi run --frozen --no-install just verify dist-check`. The offline suite
  passed 1,481 tests and 948 subtests. The Windows-specific DTC test was skipped on macOS.
  The separate read-only `just test-hardware` run passed all three tests.
- The locked source and managed Nordic tools passed verification. Clean A/B builds in a fresh
  build directory exported contracts that passed `--policy multifunction-v2 --check` against
  the reviewed copies. A new PCA10059 build produced two byte-identical 398,790-byte DFU ZIPs
  with SHA-256 `b3669e1fcc02f5836382a546b27ffe977d0f90cd9c211e000572ea57754d0c5d`.
- BLEngine passed `just verify`, `just lint`, `just test::tools-fixture` (1,680 tests) and
  `just desktop::desktop-e2e` (27 tests). The test suite covers late ARM replies, admission
  after a boot change, manual bonding cleanup and interruption of an idle desktop poll.

## Mobile radio runs

Both DKs passed live readback against their reviewed contracts. The two phones used the host
artifacts from the [previous candidate](2026-12-15-nrftest-identity-model.md). The APK and App
tree digests were rechecked before installation. Android used DK-A and iOS used DK-B concurrently
for each surface. Each `python -m tools.rf sequence` invocation used a new output directory and
fresh leases. Android root use was scoped to test-host permissions and scene IPC.

Each lane ran `notification`, `indication`, `auto-connect`, `cancellation`, `write-reject`,
`ccc-enable-reject`, `ccc-disable-reject` and `recovery`. The local evidence paths follow
`.work/<lane>/peer-admission-<attempt>/`.

| Lane | Attempt | Session | Host digest prefix |
|---|---|---|---|
| `android-native-sequence` | `304065d8-8230-4088-bf2d-9d6e63acdee9` | `e6e4ec91-4e24-4c8e-ae66-7f48011d7a6b` | `81757b1faf33` |
| `ios-native-sequence` | `5206c1f5-5a0c-4a0b-8371-4bec5645879c` | `e162ef09-ec7b-4028-9e21-e8ef21d869de` | `c98bd56c7dec` |
| `flutter-android-managed` | `622c1da9-d231-4842-9dab-b89e62404670` | `6519bc64-0f57-42a8-a67a-9a6962e46ae6` | `c8c6758c2c29` |
| `flutter-ios-managed` | `548e5d0c-6c4b-4e3e-b2d1-85ac925ac9ba` | `52ade5fa-5a5f-40b4-98a8-49341b1d9f20` | `41c447c343b1` |
| `tauri-android-managed` | `74bda527-9503-4b1b-8eed-39a2bac054b6` | `27e6dbed-317e-46e1-ba98-6c0cdc879b60` | `4feb1e1ec2ae` |
| `tauri-ios-managed` | `21804963-4465-4022-b9d8-5e01819ef78d` | `edb5cfda-9d78-4502-913b-403f73e300a2` | `1d2d6a940b58` |

A fresh `rf_runtime()` process verified all six complete sessions and all 48 individual
scene bundles against the current wheel. The six session receipts reported `released`,
the scene cleanup lists were empty and both DK leases could be reacquired and released.
Historical inspection read the preceding 24 scene bundles. Normal verification rejected each
of the six previous cancellation bundles because the wheel digest had changed.

## macOS and remaining scope

`just desktop::apple-faults` passed `radio-write-reject` (18 steps), `radio-ccc-enable-reject`
(13 steps) and `radio-ccc-disable-reject` (19 steps). Each fixture stopped after its case.
Local evidence is in `.work/desktop-radio/faults-c06be011-0be3-456a-a548-e3d27664b148/`.

These results cover eight mobile scenes per client and three desktop fault scenes. The manual
pairing window and Service Changed timing were exercised offline. No manual OS pairing, DK
flash, hardware reset, radio toggle, Windows execution or long-duration run was performed.
