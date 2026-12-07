# `flutter_bleng` API 参考手册

[English](API.md) · [简体中文](API.zh.md)

面向 **Android（API 31+）**、**iOS** 与 **macOS** 的 BLEngine Flutter 类型化接口手册，底层通过 `dart:ffi` 直接绑定统一的 `crates/bleng-ffi` 原生镜像。

> **核心速览（TL;DR）：** 调用一次 `await createBlengCentral()` 即可装配并启动当前平台的 `BlengCentral` 会话。所有 `begin*` 仅做同步参数校验与命令提交，真实蓝牙结果统一通过单次 `.wait(timeoutMs)`（操作回执）或循环 `.nextEvent(timeoutMs)`（有界拉取游标）异步观察。错误处理请严格基于稳定的 `failure.code` 分支（切勿解析展示用的 `failure.message`），退出时调用 `await central.close()` 显式回收原生资源。

## 目录

- [五步快速开始](#五步快速开始)
- [四条核心调用契约](#四条核心调用契约)
- [公开能力速查表](#公开能力速查表)
  - [1. 会话生命周期（`createBlengCentral` 与 `BlengCentral`）](#1-会话生命周期createblengcentral-与-blengcentral)
  - [2. 广播扫描（`BlengScan` 与 `BlengScanStop`）](#2-广播扫描blengscan-与-blengscanstop)
  - [3. 外设句柄、连接与链路控制](#3-外设句柄连接与链路控制)
  - [4. GATT 拓扑、特征/描述符读写与通知订阅](#4-gatt-拓扑特征描述符读写与通知订阅)
  - [5. 适配器状态流、设备清点认领与伴随设备在场](#5-适配器状态流设备清点认领与伴随设备在场)
- [常见任务范式](#常见任务范式)
- [常见错误码（`domain` / `code`）分支速查表](#常见错误码domain--code分支速查表)
- [各平台宿主权限与工程配置清单](#各平台宿主权限与工程配置清单)

## 五步快速开始

```dart
import 'dart:typed_data';
import 'package:flutter_bleng/flutter_bleng.dart';

Future<void> runSample() async {
  // 1. 装配、登记原生保留并启动当前平台的 Central Owner。
  final central = await createBlengCentral();

  try {
    // 2. 提交扫描并等待扫描真正启动的回执。
    final scan = central.beginScan(
      const ScanOptions(
        serviceUuids: <BluetoothUuid>[],
        allowDuplicates: false,
      ),
    );
    final started = await scan.waitUntilStarted(5000);
    if (started.failure != null) return;

    // 3. 从有界扫描游标拉取一条广播，随后显式停止扫描。
    final next = await scan.nextEvent(5000);
    final stop = scan.beginStop().stop;
    if (stop != null) await stop.wait(5000);

    final ad = next.advertisement;
    if (ad == null) return;

    // 4. 发起连接、发现 GATT 拓扑并读取首个可读特征。
    final connect = ad.peripheral.beginConnect().connect;
    if (connect == null) return;
    final linked = await connect.wait(10000);
    final connection = linked.connection;
    if (connection == null) return;

    final discovery = connection.beginDiscoverGatt().discovery;
    final discovered = await discovery?.wait(10000);
    final session = discovered?.session;
    if (session != null) {
      for (final service in session.services()) {
        for (final ch in service.characteristics()) {
          if (ch.properties().read) {
            final readResult = await ch.beginRead().read?.wait(5000);
            final Uint8List? bytes = readResult?.value;
            if (bytes != null) {
              // 处理读取到的字节负载...
            }
          }
        }
      }
    }

    await connection.beginDisconnect().disconnect?.wait(5000);
  } finally {
    // 5. 显式关闭会话并校验原生资源归零。
    await central.close();
  }
}
```

## 四条核心调用契约

```mermaid
flowchart LR
    Create["createBlengCentral()"] --> Central["BlengCentral"]
    Central -->|"beginScan"| Scan["BlengScan"]
    Scan -->|"nextEvent"| Periph["BlengPeripheral"]
    Central -->|"adopt*"| Periph
    Periph -->|"beginConnect + wait"| Conn["BlengConnection"]
    Conn -->|"beginDiscoverGatt"| Gatt["BlengGattSession"]
    Gatt -->|"services()"| Svc["BlengGattService"]
    Svc -->|"characteristics()"| Char["BlengGattCharacteristic"]
    Char -->|"beginRead / Write"| IO["类型化读写操作"]
    Char -->|"beginSubscription"| Sub["BlengSubscription"]
    Char -->|"descriptors()"| Desc["BlengGattDescriptor"]
```

| 返回形状 | 典型接口 | 如何等待与消费 |
|---|---|---|
| **单次操作（Operation）** | `beginConnect`、`beginDiscoverGatt`、`beginRead`、`beginWrite`、`beginReadRssi`、`beginQueryMtu`、`beginRequestMtu`、`beginBond`、`beginDeviceQuery` | 调用一次 `.wait(timeoutMs)` 等待终结；结算前可随时独立调用 `.cancel()` |
| **有界拉取游标（Pull Cursor）** | `BlengScan`、`BlengSubscription`、`BlengAdapterObservation`、`BlengCompanionPresence` | 循环调用 `.nextEvent(timeoutMs)`（同一游标同一时刻仅限一个挂起拉取；底层单次 FFI 跨越最多批量排空 64 条缓存）；`.detach()` 仅结束本地观察 |
| **保留型终态（Retained End）** | `connection.awaitEnd(timeoutMs)`、`bond.nextState(timeoutMs)` | 事实被引擎保留、可延后或重复读取，准确返回 `requested`、`unrequested` 或 `ownerClosed` |

1. **提交（`begin*`）不等于完成（`wait`）**：`begin*` 仅完成参数校验并将命令提交进 Rust `Bleng` 队列，返回带 `.wait(timeoutMs)` 和 `.cancel()` 的操作句柄或流游标。务必 `await` 对应的 `wait` / `waitUntilStarted` / `waitUntilEnabled` 以确认真实蓝牙结果。
2. **错误是结构化数据（`BlengFailureInfo`）**：所有操作结果都通过可选字段 `BlengFailureInfo? failure`（含 `domain`、`code`、`message` 与可选 `platform` 原生错误详情）返回失败原因。业务代码**只应根据稳定的 `failure.code` 做逻辑分支**（例如 `'bleng.timeout'`、`'bleng.cancelled'` 或 `code.endsWith('.not_supported')`），切勿解析展示用的 `message` 字符串。
3. **有界批量拉取游标（`nextEvent`）**：扫描、通知、适配器状态与伴随设备在场均采用单挂起拉取模型。`BlengScan` 与 `BlengSubscription` 在底层每次跨越 FFI 最多批量排空 64 条已就绪数据并在 Dart 队列内逐条交付，避免 UI 帧繁忙导致底层溢出；若调用方长期停止拉取导致底层有界缓冲区满，流会以 `ended.reason == BlengEndReason.overflowed` 显式终结，绝不静默丢包。
4. **取消是独立请求回执，绝非状态回滚**：调用 `cancel()` 返回 `BlengReceipt`（其 `outcome` 为 `CancelOutcome.requested` / `notInFlight` / `notCancellable`），代表引擎是否受理了取消请求；操作的最终结算结果仍需通过原有的 `wait` 观察。

## 公开能力速查表

### 1. 会话生命周期（`createBlengCentral` 与 `BlengCentral`）

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `createBlengCentral({lifecycle, centralFactory})` | `Future<BlengCentral>` | 初始化平台插件（`ensureReady`），按系统构造 `Central.nativeAndroid()` 或 `Central.nativeApple()`，在启动前完成进程级原生保留登记（`hold`）并启动引擎。失败时抛出 `BlengOperationException`（若清理未归零则抛出携带重试闭包的 `BlengStartupCleanupException`）。 |
| `central.adapter` / `central.initialize()` | `AdapterSnapshot` / `BlengStartResult` | 返回启动时间点的 `AdapterSnapshot`（`state`、`scanAuthorization`、`connectionAuthorization`、`name`）；关闭后调用返回 `submissionUnavailable`。 |
| `central.close()` | `Future<BlengCloseResult>` | 幂等排空并关闭 Rust Owner、释放原生保留 token，返回 `BlengCloseResult(closed: bool, failure: BlengFailureInfo?)`。 |

### 2. 广播扫描（`BlengScan` 与 `BlengScanStop`）

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `central.beginScan(ScanOptions options)` | `BlengScan` | 提交过滤或无过滤扫描（支持 `serviceUuids`、`allowDuplicates`、`manufacturerData`、`serviceData`、`namePrefix`）。 |
| `scan.waitUntilStarted(int timeoutMs)` | `Future<BlengReceipt>` | 单次消费回执，确认系统蓝牙扫描器真正进入运行态。 |
| `scan.cancelStart()` | `Future<BlengReceipt>` | 请求取消尚未完成的扫描启动过程。 |
| `scan.nextEvent(int timeoutMs)` | `Future<BlengScanNext>` | 拉取一条 `{ advertisement?, ended?, failure? }`（底层单次跨 FFI 最多批量排空 64 条广播）。 |
| `scan.beginStop()` | `BlengScanStopSubmission` | 提交停止扫描命令；通过 `stop?.wait(timeoutMs)` 等待停止完成（或调用 `stop?.cancel()`）。 |
| `scan.isScanning()` | `bool` | 查询当前扫描游标是否仍处于活跃扫描态。 |
| `scan.detach()` / `scan.dispose()` | `void` | 仅结束本地 Dart 观察游标，**不会停止系统底层蓝牙扫描**。 |

### 3. 外设句柄、连接与链路控制

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `peripheral.key()` / `localName()` / `samePeripheral(other)` | `String` / `String?` / `bool` | 读取当前 Owner 作用域内的外设稳定键与最近广播名称。 |
| `peripheral.beginConnect()` / `beginAutoConnect()` | `BlengConnectSubmission` | 发起单次直连或平台常驻自动重连；调用 `connect?.wait(timeoutMs)` 获取 `BlengConnectResult({ connection?, failure? })`，或调用 `connect?.cancel()`。 |
| `connection.localName()` / `isConnected()` / `sameConnection(other)` | `String?` / `bool` / `bool` | 读取活跃连接句柄的同步状态属性。 |
| `connection.awaitEnd(int timeoutMs)` | `Future<BlengConnectionNext>` | 观察保留型链路断开终态（`requested`、`unrequested`、`ownerClosed`），断链后晚调用仍可准确读取。 |
| `connection.beginDisconnect()` | `BlengDisconnectSubmission` | 主动断开连接；调用 `disconnect?.wait(timeoutMs)` 确认断开结果。 |
| `connection.beginDiscoverGatt()` | `BlengGattDiscoverySubmission` | 执行服务/特征/描述符拓扑发现；`discovery?.wait(timeoutMs)` 返回全新代次的 `BlengGattSession`。 |
| `connection.beginReadRssi()` | `BlengRssiSubmission` | 读取当前链路实时 RSSI（dBm，`0` 与负值均为合法读数）。 |
| `connection.beginQueryMtu()` / `beginRequestMtu(int mtu)` | `BlengMtuSubmission` | 查询当前 ATT MTU 或请求协商新 MTU（`23..517`；Apple 平台诚实返回 `*.not_supported`）。 |
| `connection.beginSetConnectionPriority(priority)` | `BlengPrioritySubmission` | 请求调整连接间隔优先级（`balanced`、`high`、`lowPower`）。 |
| `connection.beginGattCacheRefresh()` | `BlengCacheRefreshSubmission` | 请求刷新 Android 底层 GATT 缓存（Apple 平台返回 `*.not_supported`）。 |
| `connection.beginBond({pin})` / `beginRemoveBond()` | `BlengBondSubmission` | 触发或移除系统配对绑定；通过 `bond?.wait(timeoutMs)` 等待结果并用 `bond?.nextState(timeoutMs)` 观察进度。 |

### 4. GATT 拓扑、特征/描述符读写与通知订阅

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `session.services()` / `sameSession(other)` | `List<BlengGattService>` / `bool` | 枚举已发现服务。每次重新执行 `beginDiscoverGatt()` 都会生成新会话代次；旧句柄会被 `bleng.not_ready.gatt_not_ready` 安全拒绝。 |
| `service.uuid()` / `kind()` / `characteristics()` | `String` / `BlengServiceKind` / `List<BlengGattCharacteristic>` | 读取服务 UUID、主从类型（`primary` / `secondary`）及下属特征列表。 |
| `characteristic.uuid()` / `properties()` / `descriptors()` | `String` / `CharacteristicProperties` / `List<BlengGattDescriptor>` | 读取特征 UUID、属性位（`read`、`write`、`writeWithoutResponse`、`notify`、`indicate`）及描述符句柄。 |
| `characteristic.beginRead()` | `BlengReadSubmission` | 读取特征值；`read?.wait(timeoutMs)` 返回 `Uint8List? value`（零长度字节数组代表合法空值读取成功）。 |
| `characteristic.beginWrite(Uint8List value, WriteType type)` | `BlengWriteSubmission` | 支持带响应（`withResponse`）与无响应（`withoutResponse`）写入；`write?.wait(timeoutMs)` 返回写入完成回执。 |
| `characteristic.beginSubscription([mode])` | `BlengSubscription` | 在提交底层 CCCD 使能前原子挂载 64 条 / 16 KiB 有界通道（支持 `platformDefault`、`notify`、`indicate`）。 |
| `subscription.waitUntilEnabled(int timeoutMs)` | `Future<BlengSubscriptionResult>` | 等待使能完成并返回平台真实协商的 `{ mode?, failure? }`。 |
| `subscription.nextEvent(int timeoutMs)` | `Future<BlengSubscriptionNext>` | 拉取一条通知负载 `{ value?, ended?, failure? }`（单次 FFI 最多批量排空 64 条缓存）。 |
| `subscription.beginDisable()` / `detach()` | `BlengSubscriptionDisableSubmission` / `void` | 关闭远端 CCCD 订阅（`disable?.wait(timeoutMs)`）或仅脱离本地 Dart 观察游标。 |
| `descriptor.uuid()` / `beginRead()` / `beginWrite(value)` | `String` / `BlengReadSubmission` / `BlengWriteSubmission` | 读写普通 GATT 描述符（直接写 CCCD `0x2902` 会被显式拒绝，订阅请始终走 `beginSubscription`）。 |

### 5. 适配器状态流、设备清点认领与伴随设备在场

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `central.beginAdapterObservation()` | `BlengAdapterObservationSubmission` | 有界拉取游标（`nextEvent(timeoutMs)`、`detach()`），持续观察启动后的蓝牙开关与授权变更。 |
| `central.beginDeviceQuery(kind, [serviceUuids])` | `BlengDeviceQuerySubmission` | 查询系统 `connected`、`bonded` 或 `companion` 设备列表（`query?.wait(timeoutMs)` → `List<DeviceRecord>`）。 |
| `central.adoptPeripheral(String key)` | `BlengPeripheralAdoptSubmission` | 从当前会话已知 `key` 同步认领 `BlengPeripheral` 能力句柄，无需再次扫描即可直连。 |
| `central.adoptPlatform(String platformId)` | `BlengPlatformAdoptSubmission` | 按 Apple `CBPeripheral` UUID 或 Android MAC 地址异步认领外设句柄（`adoption?.wait(timeoutMs)`）。 |
| `central.beginCompanionPresence()` | `BlengCompanionPresenceSubmission` | 有界拉取游标（`nextEvent(timeoutMs)`、`detach()`），监听 Android `CompanionDeviceService` 在场/离场事件。 |

## 常见任务范式

### 持续拉取通知并正确区分“安静窗口”与真实错误

`nextEvent(timeoutMs)` 返回 `bleng.timeout` 仅表示该时间窗口内对端没有发包（订阅依然存活），继续下一轮拉取即可：

```dart
while (true) {
  final step = await subscription.nextEvent(5000);
  if (step.value != null) {
    onPayload(step.value!);
    continue;
  }
  if (step.ended != null) {
    // 流已终结：requested、connectionClosed、gattInvalidated、overflowed 或 ownerClosed
    break;
  }
  if (step.failure?.code == 'bleng.timeout') {
    continue; // 安静期不是故障
  }
  throw BlengOperationException(step.failure!);
}
```

### 监听对端被动断链（`awaitEnd`）

每条 `BlengConnection` 在建链成功瞬间即由 Rust 引擎自动挂载保留型断链观察槽位。即便业务层在链路断开之后才调用 `awaitEnd`，依然能准确读到保留的断链归因：

- `BlengEndReason.requested` — 由本应用主动调用 `beginDisconnect()` 触发的正常断开；
- `BlengEndReason.unrequested` — 对端主动断链、信号超出距离导致监督超时或系统关闭蓝牙；
- `BlengEndReason.ownerClosed` — 本地调用 `central.close()` 结束观察（不代表物理链路必然已断开）。

## 常见错误码（`domain` / `code`）分支速查表

业务代码请始终基于 `failure.code` 做逻辑分支（`failure.message` 仅供 UI 展示）：

| `domain` | `code` 模式 | 语义与推荐处理方式 |
|---|---|---|
| `input` | `invalid_timeout`、`invalid_mtu`、`invalid_scan_options` | 在进入 FFI 前即被 Dart 参数校验拦截；请修正调用参数（`timeoutMs` 范围 `1..86400000`，`mtu` 范围 `23..517`）。 |
| `observation` / `operation` | `bleng.timeout` | 在 `nextEvent` 上仅代表观察窗口内无新数据（继续拉取即可）；在 `wait` 上代表调用方等待预算到期。 |
| `operation` | `bleng.cancelled` | 操作在收到显式 `.cancel()` 请求后以已取消状态终结。 |
| `operation` / `submission` | `not_supported`、`*.not_supported` | 当前操作系统不支持该操作（如在 iOS/macOS 上调用 `beginRequestMtu` 或 `beginBond`），按平台能力优雅降级即可。 |
| `submission` | `bleng.not_ready.gatt_not_ready` | 使用了已被新一轮 `beginDiscoverGatt()` 或对端 `Service Changed` 淘汰的旧 `BlengGattSession` 句柄；请重新发现 GATT。 |
| `delivery` | `delivery.detached`、`delivery.pull_busy` | 游标已在本地调用 `detach()`，或对同一游标发起了并发 `nextEvent`。 |
| `lifecycle` | `submissionUnavailable`、`central.closed`、`central.busy` | `BlengCentral` 正在关闭/已关闭，或存在尚未完成的生命周期切换。 |

## 各平台宿主权限与工程配置清单

| 目标平台 | 宿主工程需声明的权限 / Entitlements |
|---|---|
| **Android** (API 31+) | `BLUETOOTH_SCAN`（含 `neverForLocation`）与 `BLUETOOTH_CONNECT` 已由 `flutter_bleng` 插件 Manifest 自动合并；运行期扫描/连接前请求用户授权即可。 |
| **iOS** | 在 `ios/Runner/Info.plist` 中配置 `NSBluetoothAlwaysUsageDescription`；若需后台保活连接/通知或启用状态恢复，需勾选 `UIBackgroundModes: [bluetooth-central]`。 |
| **macOS** | 在 `macos/Runner/Info.plist` 中配置 `NSBluetoothAlwaysUsageDescription`，并在 `DebugProfile.entitlements` 与 `Release.entitlements` 中开启 `com.apple.security.device.bluetooth`。 |
