# `flutter_bleng` API 参考手册

[English](API.md) · [简体中文](API.zh.md)

面向 **Android（API 31+）**、**iOS** 与 **macOS** 的 BLEngine Flutter 地道 Dart 3 接口手册，底层通过 `dart:ffi` 直接绑定统一的 `crates/bleng-ffi` 原生镜像。

> **核心速览（TL;DR）：** 调用一次 `await createBlengCentral()` 即可装配并启动当前平台的 `BlengCentral` 会话。所有 `begin*` 仅做同步参数校验与命令提交，返回统一的泛型 `BlengOperation<T>`（`.wait([Duration])` / `.cancel()`）或有界观察游标（`.nextEvent([Duration])` + `.events()` Dart `Stream`）。所有失败统一抛出携带结构化 `BlengFailureInfo` 的 `BlengOperationException`（仅依据稳定的 `failure.code` 分支），退出时调用 `await central.close()` 显式回收原生资源。

## 目录

- [五步快速开始](#五步快速开始)
- [四条核心调用契约](#四条核心调用契约)
- [公开能力速查表](#公开能力速查表)
  - [1. 会话生命周期（`createBlengCentral` 与 `BlengCentral`）](#1-会话生命周期createblengcentral-与-blengcentral)
  - [2. 广播扫描（`BlengScan` 与 `BlengScanOptions`）](#2-广播扫描blengscan-与-blengscanoptions)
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
    // 2. 提交无过滤（或带过滤条件的）扫描并等待扫描启动确认。
    final scan = central.beginScan();
    await scan.waitUntilStarted(const Duration(seconds: 5));

    // 3. 拉取一条 Dart 3 sealed 扫描事件，随后显式停止扫描。
    final event = await scan.nextEvent(const Duration(seconds: 5));
    await scan.beginStop().wait(const Duration(seconds: 5));

    final BlengScanAdvertisement ad;
    switch (event) {
      case BlengScanAdvertisement():
        ad = event;
      case BlengScanEnded():
        return;
    }

    // 4. 发起连接、发现 GATT 拓扑并读取首个可读特征。
    final connection = await ad.peripheral
        .beginConnect()
        .wait(const Duration(seconds: 10));

    final session = await connection
        .beginDiscoverGatt()
        .wait(const Duration(seconds: 10));

    for (final service in session.services) {
      for (final ch in service.characteristics) {
        if (ch.properties.readable) {
          final Uint8List bytes = await ch
              .beginRead()
              .wait(const Duration(seconds: 5));
          // 处理读取到的字节负载...
        }
      }
    }

    await connection.beginDisconnect().wait(const Duration(seconds: 5));
  } on BlengOperationException catch (error) {
    // 仅按稳定的 error.failure.code 做分支，切勿解析 message。
    print('BLE 失败: ${error.failure}');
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
    Scan -->|"nextEvent / events()"| Periph["BlengPeripheral"]
    Central -->|"adopt*"| Periph
    Periph -->|"beginConnect + wait"| Conn["BlengConnection"]
    Conn -->|"beginDiscoverGatt"| Gatt["BlengGattSession"]
    Gatt -->|"services"| Svc["BlengGattService"]
    Svc -->|"characteristics"| Char["BlengGattCharacteristic"]
    Char -->|"beginRead / Write"| IO["BlengOperation"]
    Char -->|"beginSubscription"| Sub["BlengSubscription"]
    Char -->|"descriptors"| Desc["BlengGattDescriptor"]
```

| 返回形状 | 典型接口 | 如何等待与消费 |
|---|---|---|
| **单次操作（`BlengOperation<T>`）** | `beginConnect`、`beginDiscoverGatt`、`beginRead`、`beginWrite`、`beginReadRssi`、`beginQueryMtu`、`beginRequestMtu`、`beginBond`、`beginDeviceQuery`、`beginStop`、`beginDisable` | 调用一次 `.wait([Duration])` 返回 `T`（失败抛 `BlengOperationException`）；结算前可随时调用 `.cancel()` 获取 `Future<CancelOutcome>` |
| **有界观察游标 + `Stream<T>`** | `BlengScan`、`BlengSubscription`、`BlengAdapterObservation`、`BlengCompanionPresence` | 用 `.nextEvent([Duration])` 单步拉取或用 `.events()` 订阅 Dart `Stream`；取消订阅仅调用 `.detach()`，**绝不**停止底层扫描或远端通知 |
| **保留型终态（Retained End）** | `connection.awaitEnd([Duration])`、`bond.nextState([Duration])` | 事实被引擎保留、可延后或重复读取，准确返回 `requested`、`unrequested` 或 `ownerClosed` |

1. **提交（`begin*`）不等于完成（`wait`）**：`begin*` 仅完成参数校验并将命令提交进 Rust `Bleng` 队列，返回 `BlengOperation<T>` 或观察游标。务必 `await` 对应的 `wait` / `waitUntilStarted` / `waitUntilEnabled` 以确认真实蓝牙结果。
2. **统一结构化异常（`BlengOperationException`）**：所有提交拒绝、执行失败与生命周期错误统一抛出 `BlengOperationException`，携带 `BlengFailureInfo`（含 `domain`、`code`、`message` 与可选 `platform` 原生错误详情）。业务代码**只应根据稳定的 `failure.code` 做逻辑分支**（例如 `error.isTimeout` / `'bleng.timeout'`、`'bleng.cancelled'` 或 `code.endsWith('.not_supported')`）。
3. **有界批量拉取与 Dart 3 `sealed class` + `Stream`**：`BlengScan` 与 `BlengSubscription` 在底层单次跨 FFI 最多批量排空 64 条就绪数据并交付 `sealed class` 事件（原生支持 `switch` 穷尽匹配）。`.events()` 自动对安静期 `bleng.timeout` 重试并在终态时关闭流；若长期不拉取导致底层有界缓冲满，流以 `BlengEndReason.overflowed` 显式终结。
4. **取消是独立请求回执，绝非状态回滚**：调用 `cancel()` 正常返回 `Future<CancelOutcome>`（`requested` / `alreadyTerminal` / `notInFlight` / `notCancellable` / `ownerUnavailable`）；操作最终结算结果仍需通过原有的 `wait` 观察。

## 公开能力速查表

### 1. 会话生命周期（`createBlengCentral` 与 `BlengCentral`）

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `createBlengCentral({lifecycle})` | `Future<BlengCentral>` | 初始化平台插件（`ensureReady`），按系统构造 `Central.nativeAndroid()` 或 `Central.nativeApple()`，在启动前完成进程级原生保留登记（`hold`）并启动引擎。失败时抛出 `BlengOperationException`（若清理未归零则抛出携带重试闭包的 `BlengStartupCleanupException`）。 |
| `central.adapter` / `central.isClosed` | `AdapterSnapshot` / `bool` | 启动时间点的 `AdapterSnapshot`（`state`、`scanAuthorization`、`connectionAuthorization`、`name`）以及是否已关闭。 |
| `central.close()` | `Future<void>` | 幂等排空并关闭 Rust Owner、释放原生保留 token；若清理失败或资源未归零则抛出 `BlengOperationException`。 |

### 2. 广播扫描（`BlengScan` 与 `BlengScanOptions`）

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `central.beginScan([BlengScanOptions options])` | `BlengScan` | 提交过滤或无过滤扫描（全可选具名参数：`serviceUuids: List<String>`、`allowDuplicates`、`namePrefix`、`exactName`、`companyId`、`minRssi`、`manufacturerData`、`android`）。 |
| `scan.waitUntilStarted([Duration timeout])` | `Future<void>` | 单次消费确认系统蓝牙扫描器真正进入运行态。 |
| `scan.cancelStart()` | `Future<CancelOutcome>` | 请求取消尚未完成的扫描启动过程。 |
| `scan.nextEvent([Duration timeout])` | `Future<BlengScanEvent>` | 拉取一条 sealed 事件（`BlengScanAdvertisement` 或 `BlengScanEnded`，底层单次跨 FFI 最多批量排空 64 条广播）。 |
| `scan.events({Duration pollTimeout})` | `Stream<BlengScanEvent>` | 基于 `nextEvent` 的 Dart `Stream` 视图；取消订阅仅调用 `detach()`。 |
| `scan.beginStop()` | `BlengOperation<void>` | 提交停止扫描命令；通过 `.wait([Duration])` 等待停止完成（或调用 `.cancel()`）。 |
| `scan.isScanning` | `bool` | Getter，查询当前扫描游标是否仍处于活跃扫描态。 |
| `scan.detach()` | `void` | 仅结束本地 Dart 观察游标，**不会停止系统底层蓝牙扫描**。 |

### 3. 外设句柄、连接与链路控制

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `peripheral.key` / `localName` / `samePeripheral(other)` | `String` / `String?` / `bool` | 读取当前 Owner 作用域内的外设稳定键与最近广播名称。 |
| `peripheral.beginConnect()` / `beginAutoConnect()` | `BlengOperation<BlengConnection>` | 发起单次直连或平台常驻自动重连。 |
| `connection.localName` / `isConnected` / `sameConnection(other)` | `String?` / `bool` / `bool` | 读取活跃连接句柄的同步状态属性。 |
| `connection.awaitEnd([Duration timeout])` | `Future<BlengEnd>` | 观察保留型链路断开终态（`requested`、`unrequested`、`ownerClosed`），断链后晚调用仍可准确读取。 |
| `connection.beginDisconnect()` | `BlengOperation<void>` | 主动断开连接。 |
| `connection.beginDiscoverGatt()` | `BlengOperation<BlengGattSession>` | 执行服务/特征/描述符拓扑发现，返回全新代次的 `BlengGattSession`。 |
| `connection.beginReadRssi()` | `BlengOperation<int>` | 读取当前链路实时 RSSI（dBm，`0` 与负值均为合法读数）。 |
| `connection.beginQueryMtu()` / `beginRequestMtu(int mtu)` | `BlengOperation<MtuInfo>` | 查询当前 ATT MTU 或请求协商新 MTU（`23..517`；Apple 平台抛出 `*.not_supported`）。 |
| `connection.beginSetConnectionPriority(priority)` | `BlengOperation<void>` | 请求调整连接间隔优先级（`balanced`、`high`、`lowPower`）。 |
| `connection.beginGattCacheRefresh()` | `BlengOperation<void>` | 请求刷新 Android 底层 GATT 缓存（Apple 平台抛出 `*.not_supported`）。 |
| `connection.beginBond({pin})` / `beginRemoveBond()` | `BlengBond`（继承 `BlengOperation<BondState>`） | 触发或移除系统配对绑定；通过 `.wait([Duration])` 等待结果并用 `.nextState([Duration])` 观察进度。 |

### 4. GATT 拓扑、特征/描述符读写与通知订阅

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `session.services` / `sameSession(other)` | `List<BlengGattService>` / `bool` | 枚举已发现服务。旧代次句柄会被 `bleng.not_ready.gatt_not_ready` 安全拒绝。 |
| `service.uuid` / `kind` / `characteristics` | `String` / `BlengServiceKind` / `List<BlengGattCharacteristic>` | 读取服务 UUID、主从类型（`primary` / `secondary`）及下属特征列表。 |
| `characteristic.uuid` / `properties` / `descriptors` | `String` / `CharacteristicProperties` / `List<BlengGattDescriptor>` | 读取特征 UUID、属性位及描述符句柄。 |
| `characteristic.beginRead()` | `BlengOperation<Uint8List>` | 读取特征值（零长度 `Uint8List(0)` 代表合法空值读取成功）。 |
| `characteristic.beginWrite(Uint8List value, WriteType type)` | `BlengOperation<void>` | 支持带响应（`withResponse`）与无响应（`withoutResponse`）写入。 |
| `characteristic.beginSubscription([mode])` | `BlengSubscription` | 在提交底层 CCCD 使能前原子挂载 64 条 / 16 KiB 有界通道（支持 `platformDefault`、`requireNotification`、`requireIndication`）。 |
| `subscription.waitUntilEnabled([Duration timeout])` | `Future<NotificationMode?>` | 等待使能完成并返回平台真实协商的订阅模式。 |
| `subscription.nextEvent([Duration timeout])` / `events()` | `Future<BlengSubscriptionEvent>` / `Stream<BlengSubscriptionEvent>` | 拉取或流式消费 sealed 事件（`BlengSubscriptionValue` / `BlengSubscriptionEnded`）。 |
| `subscription.beginDisable()` / `detach()` | `BlengOperation<void>` / `void` | 关闭远端 CCCD 订阅或仅脱离本地 Dart 观察游标。 |
| `descriptor.uuid` / `beginRead()` / `beginWrite(value)` | `String` / `BlengOperation<Uint8List>` / `BlengOperation<void>` | 读写普通 GATT 描述符（直接写 CCCD `0x2902` 会被显式拒绝，订阅请始终走 `beginSubscription`）。 |

### 5. 适配器状态流、设备清点认领与伴随设备在场

| 方法签名 | 返回类型 | 行为与契约 |
|---|---|---|
| `central.beginAdapterObservation()` | `BlengAdapterObservation` | 拉取游标 + `.events()` 流，交付 sealed `BlengAdapterSnapshotEvent` / `BlengAdapterEnded`。 |
| `central.beginDeviceQuery(kind, [serviceUuids])` | `BlengOperation<List<DeviceRecord>>` | 查询系统 `connected`、`bonded` 或 `companion` 设备列表。 |
| `central.adoptPeripheral(String key)` | `BlengPeripheral` | 从当前会话已知 `key` 同步认领 `BlengPeripheral` 能力句柄，无需再次扫描即可直连。 |
| `central.adoptPlatform(String platformId)` | `BlengOperation<BlengPeripheral>` | 按 Apple `CBPeripheral` UUID 或 Android MAC 地址异步认领外设句柄。 |
| `central.beginCompanionPresence()` | `BlengCompanionPresence` | 拉取游标 + `.events()` 流，监听 Android `CompanionDeviceService` 在场/离场事件。 |

## 常见任务范式

### 流式订阅通知与穷尽 `switch`

```dart
final sub = characteristic.beginSubscription();
await sub.waitUntilEnabled(const Duration(seconds: 5));

await for (final event in sub.events()) {
  switch (event) {
    case BlengSubscriptionValue(:final value):
      onPayload(value);
    case BlengSubscriptionEnded(:final end):
      // 流已终结：requested、connectionClosed、gattInvalidated、overflowed 或 ownerClosed
      print('订阅结束: ${end.reason.name}');
  }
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
| `input` | `invalid_timeout`、`invalid_mtu`、`invalid_scan_options` | 在进入 FFI 前即被 Dart 参数校验拦截；请修正调用参数（`Duration` 范围 `1ms..24h`，`mtu` 范围 `23..517`）。 |
| `observation` / `operation` | `bleng.timeout` | 在 `nextEvent` 上仅代表观察窗口内无新数据（`.events()` 会自动重试）；在 `wait` 上代表调用方等待预算到期。 |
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
