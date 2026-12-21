# nrftest wheel and mobile fault replay, 2026-12-15

These candidate runs used the BLEngine working tree based on `d231547f` and the nrftest
working tree based on `74c0b70`. Both include uncommitted changes. The test-only `nrftest`
0.2.0 wheel SHA-256 was `d0e642cca3eff2ea587ce0705e107396f2995df03988094adf303d8bb1052f84`.
An isolated rebuild from non-ignored source files produced the same wheel. A separate offline
Pixi installation succeeded with the locked inputs and wheel alone, without a sibling checkout.

## Scope and results

Both configured nRF52840 DKs passed read-only BTP handshake, lease and identity checks.
A separate live readback matched both reviewed v2 contracts with 15 ordered capabilities each.
Android used DK-A. The iPhone used DK-B. Firmware was unchanged. No reset, flashing, radio
toggle or manual pairing was performed. The tests concern the host-side fixture and evidence
changes. Existing candidate Apps were reused after checking their digests, with a development
build check for the React Native iPhone host.

Each successful `python -m tools.rf sequence` used `--only cancellation,write-reject,ccc-enable-reject,ccc-disable-reject`.
All six sessions released their leases and all 24 successful scene bundles passed offline replay.
The controller confirmed inactive advertising, the host reported closed resources and the cleanup
error lists were empty. Android app installation used shell privileges. The Android runner was
allowed to use root for test-host permission and scene IPC operations.

Local evidence directories follow `.work/<lane>/fixture-wheel-<attempt>/`. Device IDs, serials,
local signing information, raw receipts and APKs are excluded from this report.

| Lane | Attempt | Session | APK or App tree SHA-256 |
|---|---|---|---|
| `android-native-sequence` | `d1176a28-ad42-471e-8b5a-b7b9d1448bee` | `51677352-efab-47ac-b341-640ed1ccbe33` | `81757b1faf333c130b5b3109f52346cbd28e79951f1029987fcbbb2da1f65bae` |
| `ios-native-sequence` | `7d5d6bfe-ceca-40cb-ad1e-cf6374fd44f7` | `d4aac665-aa20-4b49-a173-87685a8b3905` | `c98bd56c7decc7166b263b3820c339ad9aa905a89f4f357ff21db3086657f59a` |
| `flutter-android-managed` | `b5addc8b-ba81-4272-af4a-345d0bc74e71` | `aef2e381-21cf-4605-9120-69e796ca19db` | `c8c6758c2c299b79f195d7eb32e06a096da32e51b073cdeacd04e7a4f9cd83b8` |
| `flutter-ios-managed` | `fc036067-fec6-489d-a33c-4ac58a9abf1c` | `57d72e23-d938-41f4-90eb-94b0ca966305` | `41c447c343b17af859e1e98a79e9bcbd91d9a6bea79e31a6d0a55eee1c553a31` |
| `tauri-android-managed` | `733fe6eb-345b-47d9-bb92-b976184fc532` | `64291429-809c-4a62-8a76-0a3d692ce413` | `4feb1e1ec2ae3991675a445305d92d3de365a0c51a5cfb78d03e0d38c273cc5b` |
| `tauri-ios-managed` | `6db9fee9-e415-46e0-87fd-2d56a08420d8` | `af9110a7-3731-4e8d-a021-d92591a781fa` | `1d2d6a940b589b091fb1f1858b4ae6d0229fb068f9586dfffc918f508132c3a2` |

## Failure retained

The initial RN iPhone attempt `40f0aef0-32d9-444c-9bf2-420f40783733` (session
`3565d8f8-d91a-4cbb-972b-bbbcca9b00d9`) failed at `cancellation` with `fault scene step 0 mismatch`.
The three rejection scenes were skipped. The fixture closed and the phone lease was released.
Four `answerAlert` rows echoed the integral timeout `4.0` as `4`. After the step comparison fix,
the original 59 rows matched the plan. The original failed verdict was preserved. The new
session in the table used the same App digest and a fresh lease. See the [observed regression](../../../../tools/tests/observed/test_ios_fault_receipt.py).

## Independent checks

On disposable copies of the RN Android `write-reject` bundle, recomputing the file inventory
still failed replay if the ARM ticket was removed, the decision was changed to `COMMIT`, the
nested receipt named `scan`, or the runtime hash was changed. The unchanged control passed.
This tests cross-record consistency. No claim is made about independently authenticated logs,
all 18 RF scenes, a new firmware install, long-term stability or ABI freeze.
