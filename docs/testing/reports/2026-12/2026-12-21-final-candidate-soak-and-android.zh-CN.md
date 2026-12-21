# 2026-12-21 最终 Rust/Embassy 候选长测与六宿主真机全量门禁报告

本报告记录 2026-12-21 最终 Rust/Embassy DK-A / DK-B 候选（含标准 BTP `GAP_DISCONNECT`
适配固件与独立安装的原生主机归档）的实机长测与六宿主（RN / Flutter / Tauri × Android / iOS）
真机 RF 结果。单次连续启动内（DK-A 第 17→409 代、DK-B 第 3→33 代），2000 包流长测、
3×30 秒串联桌面稳态、18/18 `quick`、108/108 `full` 与 12/12 双板并发探针全部一次通过。

## 固定输入

| 对象 | SHA-256 |
|---|---|
| 原生主机归档（`nrfix-native-0.2.0-macos-arm64.tar`） | `63f5809ae149f64aac11b3a11184db83f43807ffed2d2ea8c116f35435bba9e3` |
| 已安装 `nrfix` CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| 已安装 `verify_dk` SWD 探针 | `ae6190d253a6ef393e8f892be04db0c50ed941bce243b5983edbf47999aa3a98` |
| DK-A RustBuild 清单 | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B RustBuild 清单 | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A 冻结宿主（schema 8） | `b855da54abee693b5d2c316b4a486e408670a9871b60adfdb21db029852d844a` |
| DK-B 冻结宿主（schema 8） | `093059df3cdcc5d6e6a4133739178e7f13b71e88c32e69aca2240a7a16f444f9` |
| DK-A `rust-idle-v1` 绑定（`a.private`） | `dbfab1d57d0a0b18983397736aa4e7f91120cb1226470f9e52d790ba0965fadc` |
| DK-B `rust-idle-v1` 绑定（`b.private`） | `074582749f2640fb71a5a1d9ef4e292e3b7b2b13019fc2d4f081797b1c577014` |

PCA10059 未接触（仅官方被动 nRF Sniffer，不属于受控夹具门禁）。

## 实机捕获并修复的回归

首次运行 `tools.rf.native_stream`（`stream-notification-1000`，保留为诊断记录）在建链后立即
失败：原因是新版 `nrfix gatt` 的 `connected` 事件新增了 `binding_sha256` 字段，而
`tools/rf/` 下 7 个原生 runner 仍按无字段字典做严格匹配。

现已在 `native_apple.py`、`native_stream.py`、`native_mobile.py`、`native_dual.py`、
`native_change.py`、`pyo3_held.py`、`pyo3_worker.py` 统一接入严格的 `expect_connected()`
校验（仅接受旧版无字段 `connected` 或携带合法非零 64 位十六进制 `binding_sha256` 的
`connected`，其他均 fail-closed），108 项单测 / 447 subtests 全部通过。

## 实测结果

### 1. 1000 包通知 + 1000 包指示流长测（DK-A + macOS CoreBluetooth）

| 模式 | 批次 × 包数 | 总包数 | 耗时 | `passed.json` SHA-256 | 关闭后 DK-A 快照 |
|---|---:|---:|---:|---|---|
| `notification` | 10 × 100 | 1,000 | 4 分 52 秒 | `35b52c1b94eaaef5fc299a4e1ccb38f8704803469f685303157ff0609d39a332` | `c887f7c47183460d41a21ac45171264a26c62f86449b734002f0589e7c1be7a3` |
| `indication` | 10 × 100 | 1,000 | 2 分 24 秒 | `2b85ead5db7accdbb413d109d8c8faf7e9464e4e9a7ce7c85bb87562453a6f0b` | `ad1f9b6a0ee52959b7a56d4fc60df492e8b1d9eb82482a30143d371598b455a4` |

每批均独立校验逐包 HCI 完成 / 指示确认、退订后静默、零丢失、零重复、零乱序与跨批快照衔接。

### 2. 桌面端连续多轮无复位稳态（DK-A + DK-B + Apple 工作台）

汇总摘要 SHA-256：`e73c970e93c8677cdb71dcdefe39d5b933923d1fb0a86cf93e3b8a3eba804f44`（总耗时 1 分 58 秒）：

- `native_basic` 4 场景串联（`radio-connect`、`radio-gatt`、`radio-io`、`radio-write-commit`）：
  13.05 秒通过（`ddd5fb00842e...`）。
- 连续 3 轮串联 `native_peer_loss --soak-seconds 30`（累计 90 秒双连接/断链存活驻留，全程未复位）：
  - 第 1 轮：36.25 秒，DK-A 第 69 代、DK-B 第 5 代
  - 第 2 轮：34.46 秒，DK-A 第 71 代、DK-B 第 7 代
  - 第 3 轮：34.30 秒，DK-A 第 73 代、DK-B 第 9 代
  - 关闭快照：DK-A `a0c8a7a027e55b22a1f4722c965515ed5febb31739034cb65e264b6dd9e8d24b`，
    DK-B `ad6ec0b3d0317cb5a8cf9f1a9eaa77e23f99f92c0d4569c08cf69cfe5d768fc7`。

### 3. Android 真机三宿主门禁（RN / Flutter / Tauri）

每轮均通过 `tools.rf.verify_native_mobile --managed` 独立离线复验（含 `rust-idle-v1` 绑定与逐场景 SWD 回读）：

| 批次 | 档位 | 场景数 | 耗时 | DK-A 代次 | `index.json` SHA-256 |
|---|---|---:|---:|---|---|
| `rn-android-quick` | `quick` | 3/3 | 45.47 秒 | 73 → 79 | `5fcc910190d9acbb839d1bb1ad8ef9079d298ae2ec92f1927de7ad1e5cc11961` |
| `flutter-android-quick` | `quick` | 3/3 | 44.63 秒 | 79 → 85 | `55078acf3acf468c8f0ff72b813023c69938d0bbfc37bb435d9f9758ea1676f7` |
| `tauri-android-quick` | `quick` | 3/3 | 50.77 秒 | 85 → 91 | `27d79afeee2f45067d2dd2f440c93e9cdb6ad218640ee09ba9f2adf1f9fa570c` |
| `rn-android-full` | `full` | 18/18 | 426.91 秒 | 91 → 137 | `ecf31198bbc5d039fb0bb82a8ddc419ea88784efa04932215685c34c8d22dbe5` |
| `flutter-android-full` | `full` | 18/18 | 418.78 秒 | 137 → 183 | `1fcec7a1b2b780673000db80b09cf2c7e96d3589c804afd81962eed7df4f4ce4` |
| `tauri-android-full` | `full` | 18/18 | 453.41 秒 | 183 → 229 | `f40fe5c9684eafcb40118695314e65f0ec086a072e4750af1403811fb2c1a3c1` |

### 4. Android 双原生板并发探针（`native-pair` / `native-overlap`，DK-A + DK-B）

汇总摘要 SHA-256：`6a71a8f7257d06788de51180e9f460ce3330956f139f096bb12b478fbf1214cb`（6/6 全部通过）：

| 框架 | 探针 | DK-A 代次 | DK-B 代次 | `manifest.json` SHA-256 |
|---|---|---:|---:|---|
| `rn` | `native-pair` | 231 | 11 | `563d566772c2...` |
| `rn` | `native-overlap` | 233 | 13 | `b8f91c761a3a...` |
| `flutter` | `native-pair` | 235 | 15 | `9a67af0cd2bf...` |
| `flutter` | `native-overlap` | 237 | 17 | `0a22437dd21a...` |
| `tauri` | `native-pair` | 239 | 19 | `ada285505176...` |
| `tauri` | `native-overlap` | 241 | 21 | `b2246fb124e3...` |

### 5. iOS 真机三宿主门禁（RN / Flutter / Tauri）

物理 iPhone 解锁后，三宿主均完成 `quick` 与 `full`（54/54 场景），每轮均通过
`tools.rf.verify_native_mobile --managed` 独立离线复验（`rust-idle-v1` 绑定 + 逐场景 SWD 回读）：

| 批次 | 档位 | 场景数 | 耗时 | DK-A 代次 | `index.json` SHA-256 |
|---|---|---:|---:|---|---|
| `flutter-ios-quick-r3` | `quick` | 3/3 | 44.12 秒 | 241 → 247 | `22fb2c6394d2dd3ca62462de17493db743146fc6447151a5ee22b9a66b71cf65` |
| `tauri-ios-quick` | `quick` | 3/3 | 44.88 秒 | 247 → 253 | `08a03d4456692de761ae63075ae3693a55548cb122c12e4318d96a3cf61818db` |
| `rn-ios-quick` | `quick` | 3/3 | 46.90 秒 | 253 → 259 | `c1005fb1c1ac796f41cd43b67b6a7741a3db1ed0f184243b4946309ec5e6cf28` |
| `flutter-ios-full` | `full` | 18/18 | 356.71 秒 | 259 → 305 | `174278ac5732fbf82c90ce9e741393ac71904aec4851e47c28c9479b91d2bc3b` |
| `tauri-ios-full` | `full` | 18/18 | 364.27 秒 | 305 → 351 | `995f8fc9fa7e9b496ad7f8da92c948b46cab6e2d029b8375bb0a339c3a5aad77` |
| `rn-ios-full` | `full` | 18/18 | 358.76 秒 | 351 → 397 | `f5c1c988be75359aab760359c3cac7967b9ec1f111ddbc0ae224ca1dd89f2683` |

### 6. iOS 双原生板并发探针（`native-pair` / `native-overlap`，DK-A + DK-B）

汇总摘要 SHA-256：`b1d63bc1147f988ded1c50b4dff1cf62175dadc547782bf6ae6e19d17a75f7a3`（6/6 全部通过，
耗时 1 分 49 秒）：

| 框架 | 探针 | DK-A 代次 | DK-B 代次 | `manifest.json` SHA-256 |
|---|---|---:|---:|---|
| `flutter` | `native-pair` | 399 | 23 | `d6c7400969f4...` |
| `flutter` | `native-overlap` | 401 | 25 | `36528df4ba8d...` |
| `tauri` | `native-pair` | 403 | 27 | `0ee807ccfaba...` |
| `tauri` | `native-overlap` | 405 | 29 | `cff39e4cbfa6...` |
| `rn` | `native-pair` | 407 | 31 | `7f784ae235d6...` |
| `rn` | `native-overlap` | 409 | 33 | `18ebaae70c96...` |

事后独立 `nrfix inspect` 验证双板空闲快照：

- DK-A：`d9c98d461533ba58f21c2d53b842005dba3c719f797b938d1903e27a52f5cf85`（第 409 代，`idle=true`，`observation_enabled=false`）
- DK-B：`d43ae53f9e13d4cec26b4568637f1dc1953ebe60cf09366d17ad45ee35a6a5b6`（第 33 代，`idle=true`，`observation_enabled=false`）
