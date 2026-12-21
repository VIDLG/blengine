# 2026-12-21 Final Rust/Embassy candidate soak and 6-host mobile RF gate

This report records real-hardware soak and full 6-host (RN / Flutter / Tauri × Android / iOS)
mobile RF results on the 2026-12-21 Rust/Embassy DK-A and DK-B candidate (`GAP_DISCONNECT`-enabled
firmware + clean-installed native host bundle). All 18 `quick` scenes, 108 `full` scenes, 12
dual-DK concurrent probes, 2,000 stream packets, and 3×30s chained desktop soak rounds passed on a
single continuous boot per DK (DK-A gen 17 → 409, DK-B gen 3 → 33).

## Pinned inputs

| Input | SHA-256 |
|---|---|
| Native host archive (`nrfix-native-0.2.0-macos-arm64.tar`) | `63f5809ae149f64aac11b3a11184db83f43807ffed2d2ea8c116f35435bba9e3` |
| Installed `nrfix` CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| Installed `verify_dk` SWD worker | `ae6190d253a6ef393e8f892be04db0c50ed941bce243b5983edbf47999aa3a98` |
| DK-A RustBuild manifest | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B RustBuild manifest | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A frozen schema-8 host | `b855da54abee693b5d2c316b4a486e408670a9871b60adfdb21db029852d844a` |
| DK-B frozen schema-8 host | `093059df3cdcc5d6e6a4133739178e7f13b71e88c32e69aca2240a7a16f444f9` |
| DK-A `rust-idle-v1` binding (`a.private`) | `dbfab1d57d0a0b18983397736aa4e7f91120cb1226470f9e52d790ba0965fadc` |
| DK-B `rust-idle-v1` binding (`b.private`) | `074582749f2640fb71a5a1d9ef4e292e3b7b2b13019fc2d4f081797b1c577014` |

PCA10059 was untouched (passive official nRF Sniffer only; outside the managed-fixture gate).

## Regression caught and fixed during live execution

The first `tools.rf.native_stream` attempt (`stream-notification-1000`, preserved as diagnostic
history) failed immediately after connection because the current `nrfix gatt` CLI emits
`{"event": "connected", "binding_sha256": "<64-hex>"}` while seven `tools/rf/` native runners still
matched `{"event": "connected"}` strictly with no fields.

Added strict `expect_connected()` validation (accepting either legacy fieldless `connected` or
`connected` with a 64-hex non-zero `binding_sha256`, failing closed on anything else) across
`native_apple.py`, `native_stream.py`, `native_mobile.py`, `native_dual.py`, `native_change.py`,
`pyo3_held.py`, and `pyo3_worker.py` (108 unit tests / 447 subtests passed).

## Observed results

### 1. 1,000-packet notification and 1,000-packet indication stream soak (DK-A + macOS CoreBluetooth)

| Mode | Batches × size | Values | Duration | `passed.json` SHA-256 | Closing DK-A snapshot |
|---|---:|---:|---:|---|---|
| `notification` | 10 × 100 | 1,000 | 4m52s | `35b52c1b94eaaef5fc299a4e1ccb38f8704803469f685303157ff0609d39a332` | `c887f7c47183460d41a21ac45171264a26c62f86449b734002f0589e7c1be7a3` |
| `indication` | 10 × 100 | 1,000 | 2m24s | `2b85ead5db7accdbb413d109d8c8faf7e9464e4e9a7ce7c85bb87562453a6f0b` | `ad1f9b6a0ee52959b7a56d4fc60df492e8b1d9eb82482a30143d371598b455a4` |

Every batch verified per-packet HCI completion / indication confirmation, post-unsubscribe silence,
zero loss, zero duplicates, zero reordering, and monotonic snapshot chaining.

### 2. Chained multi-round desktop soak (DK-A + DK-B + Apple workbench)

Summary SHA-256: `e73c970e93c8677cdb71dcdefe39d5b933923d1fb0a86cf93e3b8a3eba804f44` (total 1m58s):

- `native_basic` 4-scene batch (`radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`):
  13.05s, passed (`ddd5fb00842e...`).
- Three consecutive chained rounds of `native_peer_loss --soak-seconds 30` (90s cumulative active
  dual-link + surviving-link dwell without resetting either DK):
  - Round 1: 36.25s, DK-A gen 69, DK-B gen 5
  - Round 2: 34.46s, DK-A gen 71, DK-B gen 7
  - Round 3: 34.30s, DK-A gen 73, DK-B gen 9
  - Closing snapshots: DK-A `a0c8a7a027e55b22a1f4722c965515ed5febb31739034cb65e264b6dd9e8d24b`,
    DK-B `ad6ec0b3d0317cb5a8cf9f1a9eaa77e23f99f92c0d4569c08cf69cfe5d768fc7`.

### 3. Android mobile RF gates (RN / Flutter / Tauri on physical Android phone)

All runs verified offline by `tools.rf.verify_native_mobile --managed` with `rust-idle-v1` binding
and per-scene SWD Flash readbacks:

| Run | Tier | Scenes | Duration | DK-A gen | `index.json` SHA-256 |
|---|---|---:|---:|---|---|
| `rn-android-quick` | `quick` | 3/3 | 45.47s | 73 → 79 | `5fcc910190d9acbb839d1bb1ad8ef9079d298ae2ec92f1927de7ad1e5cc11961` |
| `flutter-android-quick` | `quick` | 3/3 | 44.63s | 79 → 85 | `55078acf3acf468c8f0ff72b813023c69938d0bbfc37bb435d9f9758ea1676f7` |
| `tauri-android-quick` | `quick` | 3/3 | 50.77s | 85 → 91 | `27d79afeee2f45067d2dd2f440c93e9cdb6ad218640ee09ba9f2adf1f9fa570c` |
| `rn-android-full` | `full` | 18/18 | 426.91s | 91 → 137 | `ecf31198bbc5d039fb0bb82a8ddc419ea88784efa04932215685c34c8d22dbe5` |
| `flutter-android-full` | `full` | 18/18 | 418.78s | 137 → 183 | `1fcec7a1b2b780673000db80b09cf2c7e96d3589c804afd81962eed7df4f4ce4` |
| `tauri-android-full` | `full` | 18/18 | 453.41s | 183 → 229 | `f40fe5c9684eafcb40118695314e65f0ec086a072e4750af1403811fb2c1a3c1` |

### 4. Android dual-DK concurrent probes (`native-pair` and `native-overlap`, DK-A + DK-B)

Summary SHA-256: `6a71a8f7257d06788de51180e9f460ce3330956f139f096bb12b478fbf1214cb` (6/6 passed):

| Surface | Probe | DK-A gen | DK-B gen | `manifest.json` SHA-256 |
|---|---|---:|---:|---|
| `rn` | `native-pair` | 231 | 11 | `563d566772c2...` |
| `rn` | `native-overlap` | 233 | 13 | `b8f91c761a3a...` |
| `flutter` | `native-pair` | 235 | 15 | `9a67af0cd2bf...` |
| `flutter` | `native-overlap` | 237 | 17 | `0a22437dd21a...` |
| `tauri` | `native-pair` | 239 | 19 | `ada285505176...` |
| `tauri` | `native-overlap` | 241 | 21 | `b2246fb124e3...` |

### 5. iOS mobile RF gates (RN / Flutter / Tauri on physical iPhone)

After unlocking the physical iPhone, all three iOS hosts completed `quick` and `full` (54/54
scenes) with offline `tools.rf.verify_native_mobile --managed` verification (`rust-idle-v1`
binding + per-scene SWD Flash readbacks):

| Run | Tier | Scenes | Duration | DK-A gen | `index.json` SHA-256 |
|---|---|---:|---:|---|---|
| `flutter-ios-quick-r3` | `quick` | 3/3 | 44.12s | 241 → 247 | `22fb2c6394d2dd3ca62462de17493db743146fc6447151a5ee22b9a66b71cf65` |
| `tauri-ios-quick` | `quick` | 3/3 | 44.88s | 247 → 253 | `08a03d4456692de761ae63075ae3693a55548cb122c12e4318d96a3cf61818db` |
| `rn-ios-quick` | `quick` | 3/3 | 46.90s | 253 → 259 | `c1005fb1c1ac796f41cd43b67b6a7741a3db1ed0f184243b4946309ec5e6cf28` |
| `flutter-ios-full` | `full` | 18/18 | 356.71s | 259 → 305 | `174278ac5732fbf82c90ce9e741393ac71904aec4851e47c28c9479b91d2bc3b` |
| `tauri-ios-full` | `full` | 18/18 | 364.27s | 305 → 351 | `995f8fc9fa7e9b496ad7f8da92c948b46cab6e2d029b8375bb0a339c3a5aad77` |
| `rn-ios-full` | `full` | 18/18 | 358.76s | 351 → 397 | `f5c1c988be75359aab760359c3cac7967b9ec1f111ddbc0ae224ca1dd89f2683` |

### 6. iOS dual-DK concurrent probes (`native-pair` and `native-overlap`, DK-A + DK-B)

Summary SHA-256: `b1d63bc1147f988ded1c50b4dff1cf62175dadc547782bf6ae6e19d17a75f7a3` (6/6 passed,
1m49s total):

| Surface | Probe | DK-A gen | DK-B gen | `manifest.json` SHA-256 |
|---|---|---:|---:|---|
| `flutter` | `native-pair` | 399 | 23 | `d6c7400969f4...` |
| `flutter` | `native-overlap` | 401 | 25 | `36528df4ba8d...` |
| `tauri` | `native-pair` | 403 | 27 | `0ee807ccfaba...` |
| `tauri` | `native-overlap` | 405 | 29 | `cff39e4cbfa6...` |
| `rn` | `native-pair` | 407 | 31 | `7f784ae235d6...` |
| `rn` | `native-overlap` | 409 | 33 | `18ebaae70c96...` |

Final independently verified post-run idle snapshots:

- DK-A: `d9c98d461533ba58f21c2d53b842005dba3c719f797b938d1903e27a52f5cf85` (generation 409, `idle=true`, `observation_enabled=false`)
- DK-B: `d43ae53f9e13d4cec26b4568637f1dc1953ebe60cf09366d17ad45ee35a6a5b6` (generation 33, `idle=true`, `observation_enabled=false`)
