# ABI freeze inventory（人可读版）

> 本文件由 `pixi run python -m tools.abi.freeze_inventory` 生成，并由
> `tools/tests/abi/test_freeze_inventory.py` 断言与 `api-snapshots/` 一致。**不要手改。**

它是冻结**清单**，不是冻结公告：ABI 未冻结，Phase 退出条件不由本文改变。六份 reviewed 快照是
机械替身（任何漂移让 `snapshot-check` 失败），本文是给人签名看的同一份形状 + 快照里没有的两块
（JS/规格面与失败 `code` 空间）。决定本身见
[`abi-freeze-review-packet.md`](abi-freeze-review-packet.md)。

## 1. Rust Stable UniFFI 形状

| component | rust | kotlin | swift |
|---|---|---|---|
| `bleng-core`（BLeng canonical shared DTOs） | 28 个声明 | 28 个声明 | 28 个声明 |
| `bleng`（BLeng UniFFI surface (Central & views)） | 47 个声明 | 71 个声明 | 71 个声明 |

### `bleng-core` 逐符号

- **rust**（28）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`
- **kotlin**（28）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`
- **swift**（28）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`

### `bleng` 逐符号

- **rust**（47）：`BlengFfiError`、`Central`、`CentralAdapterObservation`、`CentralBond`、`CentralCompanionPresenceObservation`、`CentralConnect`、`CentralConnection`、`CentralConnectionPriority`、`CentralDescriptorRead`、`CentralDescriptorWrite`、`CentralDeviceQuery`、`CentralDisconnect`、`CentralFfiError`、`CentralGattDiscovery`、`CentralGattSession`、`CentralMtu`、`CentralNotificationDisable`、`CentralNotifications`、`CentralPeripheral`、`CentralPlatformAdoption`、`CentralRead`、`CentralRefreshGattCache`、`CentralRssi`、`CentralScan`、`CentralScanStop`、`CentralWrite`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`
- **kotlin**（71）：`BlengFfiException`、`Central`、`CentralAdapterObservation`、`CentralAdapterObservationInterface`、`CentralBond`、`CentralBondInterface`、`CentralCompanionPresenceObservation`、`CentralCompanionPresenceObservationInterface`、`CentralConnect`、`CentralConnectInterface`、`CentralConnection`、`CentralConnectionInterface`、`CentralConnectionPriority`、`CentralConnectionPriorityInterface`、`CentralDescriptorRead`、`CentralDescriptorReadInterface`、`CentralDescriptorWrite`、`CentralDescriptorWriteInterface`、`CentralDeviceQuery`、`CentralDeviceQueryInterface`、`CentralDisconnect`、`CentralDisconnectInterface`、`CentralFfiException`、`CentralGattDiscovery`、`CentralGattDiscoveryInterface`、`CentralGattSession`、`CentralGattSessionInterface`、`CentralInterface`、`CentralMtu`、`CentralMtuInterface`、`CentralNotificationDisable`、`CentralNotificationDisableInterface`、`CentralNotifications`、`CentralNotificationsInterface`、`CentralPeripheral`、`CentralPeripheralInterface`、`CentralPlatformAdoption`、`CentralPlatformAdoptionInterface`、`CentralRead`、`CentralReadInterface`、`CentralRefreshGattCache`、`CentralRefreshGattCacheInterface`、`CentralRssi`、`CentralRssiInterface`、`CentralScan`、`CentralScanInterface`、`CentralScanStop`、`CentralScanStopInterface`、`CentralWrite`、`CentralWriteInterface`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`
- **swift**（71）：`BlengFfiError`、`Central`、`CentralAdapterObservation`、`CentralAdapterObservationProtocol`、`CentralBond`、`CentralBondProtocol`、`CentralCompanionPresenceObservation`、`CentralCompanionPresenceObservationProtocol`、`CentralConnect`、`CentralConnectProtocol`、`CentralConnection`、`CentralConnectionPriority`、`CentralConnectionPriorityProtocol`、`CentralConnectionProtocol`、`CentralDescriptorRead`、`CentralDescriptorReadProtocol`、`CentralDescriptorWrite`、`CentralDescriptorWriteProtocol`、`CentralDeviceQuery`、`CentralDeviceQueryProtocol`、`CentralDisconnect`、`CentralDisconnectProtocol`、`CentralFfiError`、`CentralGattDiscovery`、`CentralGattDiscoveryProtocol`、`CentralGattSession`、`CentralGattSessionProtocol`、`CentralMtu`、`CentralMtuProtocol`、`CentralNotificationDisable`、`CentralNotificationDisableProtocol`、`CentralNotifications`、`CentralNotificationsProtocol`、`CentralPeripheral`、`CentralPeripheralProtocol`、`CentralPlatformAdoption`、`CentralPlatformAdoptionProtocol`、`CentralProtocol`、`CentralRead`、`CentralReadProtocol`、`CentralRefreshGattCache`、`CentralRefreshGattCacheProtocol`、`CentralRssi`、`CentralRssiProtocol`、`CentralScan`、`CentralScanProtocol`、`CentralScanStop`、`CentralScanStopProtocol`、`CentralWrite`、`CentralWriteProtocol`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`

## 2. JS / 规格面

### `BlengAdapterObservation.ts`

- `BlengAdapterSnapshotEvent`
- `BlengAdapterEndedEvent`
- `BlengAdapterObservation`
  - `nextEvent(timeoutMs: number): Promise<BlengAdapterNext>`
  - `detach(): void`
- `BlengAdapterObservationAccepted`
- 联合/别名：`BlengAdapterNext`、`BlengAdapterObservationSubmission`

### `BlengCentral.ts`

- `BlengAdapterSnapshot`
- `BlengCloseResult`
- `BlengInitializeOutcome`
- `BlengDeviceInfo`
- `BlengDeviceQueryOutcome`
- `BlengDeviceQuery`
  - `wait(timeoutMs: number): Promise<BlengDeviceQueryResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengDeviceQueryAccepted`
- `BlengPeripheralAdoptAccepted`
- `BlengPlatformAdoptOutcome`
- `BlengPlatformAdopt`
  - `wait(timeoutMs: number): Promise<BlengPlatformAdoptResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengPlatformAdoptAccepted`
- `BlengCentral`
  - `initialize(): Promise<BlengInitializeResult>`
  - `beginScan(options: BlengScanOptions): BlengScanSubmission`
  - `beginDeviceQuery(kind: BlengDeviceQueryKind, serviceUuids: string[]): BlengDeviceQuerySubmission`
  - `adoptPeripheral(key: string): BlengPeripheralAdoptSubmission`
  - `adoptPlatform(platformId: string): BlengPlatformAdoptSubmission`
  - `beginAdapterObservation(): BlengAdapterObservationSubmission`
  - `beginCompanionPresence(): BlengCompanionPresenceSubmission`
  - `close(): Promise<BlengCloseResult>`
- 联合/别名：`BlengAdapterState`、`BlengAuthorizationState`、`BlengInitializeResult`、`BlengDeviceQueryKind`、`BlengDeviceQueryResult`、`BlengDeviceQuerySubmission`、`BlengPeripheralAdoptSubmission`、`BlengPlatformAdoptResult`、`BlengPlatformAdoptSubmission`

### `BlengCompanionPresence.ts`

- `BlengCompanionPresenceEvent`
- `BlengCompanionPresenceEndedEvent`
- `BlengCompanionPresence`
  - `nextEvent(timeoutMs: number): Promise<BlengCompanionPresenceNext>`
  - `detach(): void`
- `BlengCompanionPresenceAccepted`
- 联合/别名：`BlengCompanionPresenceNext`、`BlengCompanionPresenceSubmission`

### `BlengConnection.ts`

- `BlengConnection`
  - `beginDisconnect(): BlengDisconnectSubmission`
  - `beginDiscoverGatt(): BlengGattDiscoverySubmission`
  - `beginReadRssi(): BlengRssiSubmission`
  - `beginRequestMtu(mtu: number): BlengMtuSubmission`
  - `beginQueryMtu(): BlengMtuSubmission`
  - `beginSetConnectionPriority(priority: BlengConnectionPriority): BlengPrioritySubmission`
  - `beginBond(pin?: string): BlengBondSubmission`
  - `beginRemoveBond(): BlengBondSubmission`
  - `beginGattCacheRefresh(): BlengGattCacheRefreshSubmission`
  - `isConnected(): boolean`
  - `localName(): string | undefined`
  - `awaitEnd(timeoutMs: number): Promise<BlengConnectionNext>`
- `BlengConnect`
  - `wait(timeoutMs: number): Promise<BlengConnectResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengDisconnect`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengPriority`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengBondProgress`
- `BlengBond`
  - `wait(timeoutMs: number): Promise<BlengBondResult>`
  - `cancel(): Promise<BlengReceipt>`
  - `nextState(timeoutMs: number): Promise<BlengBondProgressResult>`
- `BlengBondAccepted`
- `BlengBondOutcome`
- `BlengGattCacheRefresh`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengGattCacheRefreshAccepted`
- `BlengPriorityAccepted`
- `BlengConnectionEndedEvent`
- `BlengConnectAccepted`
- `BlengConnectOutcome`
- `BlengDisconnectAccepted`
- 联合/别名：`BlengConnectionPriority`、`BlengBondState`、`BlengBondSubmission`、`BlengBondResult`、`BlengBondProgressResult`、`BlengGattCacheRefreshSubmission`、`BlengPrioritySubmission`、`BlengConnectionNext`、`BlengConnectSubmission`、`BlengConnectResult`、`BlengDisconnectSubmission`

### `BlengEnd.ts`

- `BlengEnd`
- 联合/别名：`BlengEndReason`

### `BlengFailure.ts`

- `BlengPlatformDetails`
- `BlengFailureInfo`
- `BlengFailure`
- `BlengReceipt`
- 联合/别名：`BlengFailureDomain`、`BlengPlatform`、`BlengCancelOutcome`

### `BlengGatt.ts`

- `BlengCharacteristicProperties`
- `BlengGattDescriptor`
  - `uuid(): string`
  - `beginRead(): BlengDescriptorReadSubmission`
  - `beginWrite(value: ArrayBuffer): BlengDescriptorWriteSubmission`
- `BlengDescriptorRead`
  - `wait(timeoutMs: number): Promise<BlengDescriptorReadResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengDescriptorWrite`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengDescriptorReadAccepted`
- `BlengDescriptorWriteAccepted`
- `BlengDescriptorReadOutcome`
- `BlengGattSession`
  - `services(): BlengGattService[]`
- `BlengGattService`
  - `uuid(): string`
  - `kind(): BlengServiceKind`
  - `characteristics(): BlengGattCharacteristic[]`
- `BlengGattCharacteristic`
  - `uuid(): string`
  - `properties(): BlengCharacteristicProperties`
  - `descriptors(): BlengGattDescriptor[]`
  - `beginRead(): BlengReadSubmission`
  - `beginWrite(value: ArrayBuffer, writeType: BlengWriteType): BlengWriteSubmission`
  - `beginSubscription(mode: BlengNotificationModeRequest): BlengSubscriptionSubmission`
- `BlengGattDiscovery`
  - `wait(timeoutMs: number): Promise<BlengGattDiscoveryResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengRead`
  - `wait(timeoutMs: number): Promise<BlengReadResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengWrite`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengRssi`
  - `wait(timeoutMs: number): Promise<BlengRssiResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengMtuInfo`
- `BlengMtu`
  - `wait(timeoutMs: number): Promise<BlengMtuResult>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengGattDiscoveryAccepted`
- `BlengGattSessionOutcome`
- `BlengReadAccepted`
- `BlengWriteAccepted`
- `BlengRssiAccepted`
- `BlengMtuAccepted`
- `BlengReadOutcome`
- `BlengRssiOutcome`
- `BlengMtuOutcome`
- 联合/别名：`BlengWriteType`、`BlengDescriptorReadSubmission`、`BlengDescriptorReadResult`、`BlengDescriptorWriteSubmission`、`BlengServiceKind`、`BlengGattDiscoverySubmission`、`BlengGattDiscoveryResult`、`BlengReadSubmission`、`BlengWriteSubmission`、`BlengReadResult`、`BlengRssiSubmission`、`BlengRssiResult`、`BlengMtuSubmission`、`BlengMtuResult`

### `BlengScan.ts`

- `BlengScanOptions`
- `BlengAndroidScanOptions`
- `BlengManufacturerDataFilter`
- `BlengManufacturerData`
- `BlengServiceData`
- `BlengPeripheral`
  - `key(): string`
  - `localName(): string | undefined`
  - `beginConnect(): BlengConnectSubmission`
  - `beginAutoConnect(): BlengConnectSubmission`
- `BlengScanAdvertisement`
- `BlengScanAdvertisementEvent`
- `BlengScanEndedEvent`
- `BlengScanStop`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengScan`
  - `waitUntilStarted(timeoutMs: number): Promise<BlengReceipt>`
  - `cancelStart(): Promise<BlengReceipt>`
  - `isScanning(): boolean`
  - `nextEvent(timeoutMs: number): Promise<BlengScanNext>`
  - `beginStop(): BlengScanStopSubmission`
  - `detach(): void`
- `BlengScanAccepted`
- `BlengScanStopAccepted`
- 联合/别名：`BlengAndroidScanMode`、`BlengAndroidScanPhy`、`BlengScanNext`、`BlengScanSubmission`、`BlengScanStopSubmission`

### `BlengSubscription.ts`

- `BlengSubscription`
  - `waitUntilEnabled(timeoutMs: number): Promise<BlengSubscriptionResult>`
  - `cancel(): Promise<BlengReceipt>`
  - `nextEvent(timeoutMs: number): Promise<BlengSubscriptionNext>`
  - `beginDisable(): BlengSubscriptionDisableSubmission`
  - `detach(): void`
- `BlengSubscriptionDisable`
  - `wait(timeoutMs: number): Promise<BlengReceipt>`
  - `cancel(): Promise<BlengReceipt>`
- `BlengSubscriptionValueEvent`
- `BlengSubscriptionEndedEvent`
- `BlengSubscriptionAccepted`
- `BlengSubscriptionOutcome`
- `BlengSubscriptionDisableAccepted`
- 联合/别名：`BlengNotificationModeRequest`、`BlengNotificationMode`、`BlengSubscriptionNext`、`BlengSubscriptionSubmission`、`BlengSubscriptionResult`、`BlengSubscriptionDisableSubmission`

入口标识（D9）：包名 `@blengine/react-native-bleng`、`createBlengCentral()`、
`getBlengCentral()`、`BlengProvider`、`BlengCentral`。
JS 便利面（`src/index.ts` 的非规格再导出，冻结时一并算）：
- `./pending`（D7 的 async/await 派生层）：`Operation`、`OperationSubmission`、`requireAccepted`、`requireOutcome`、`PendingOperation`、`AbortSignalLike`、`BlengOperationError`、`isBlengFailure`、`wasCancelRequested`、`pendingOperation`、`run`
- `./reason`：`failureReason`
- `./provider`：`BlengProvider`、`useBlengCentral`
- `./central`：`closeBlengCentral`、`createBlengCentral`、`getBlengCentral`
- `./share`：`shareLane`
- `./watch`：`watchAdapter`、`watchEnd`、`StopWatching`

## 3. 失败 `code` 空间（D4：只允许追加）

一个 `code` 只有在下列四种组合下才是 wire 字符串，所以按**形状**分组：同一形状内的
字面量就是全部可选值。
两端的 `BlengFailureMapping` 不做二次命名，桥级只额外产生一个 `bridgeFailure`。

### `bleng.<code>` — BlengError 映射（22）

```text
closed
cancelled
operation_result_consumed
disconnected
not_ready.backend_not_assembled
not_ready.not_initialized
not_ready.scan_not_active
not_ready.connection_not_active
not_ready.gatt_not_ready
not_ready.subscription_not_active
busy.scan
busy.peripheral
busy.gatt
busy.operation
busy.backend_slot_occupied
resource_exhausted.pending_waiters
resource_exhausted.submission_queue
resource_exhausted.identifiers
contract_failure.invalid_command_id
timeout
transport_fault
worker_stopped
```

### `bleng.dispatch_rejected.<code>` — CommandDispatchError 映射（6）

```text
closed
invalid_request
invalid_state
resource_exhausted
backend_unavailable
not_supported
```

### `<path>.<code>` — ble_failure / gate_failure，path ∈ `bleng.operation`、`bleng.assembly`、`bleng.cleanup`、`provider`（18）

```text
permission
adapter_unavailable
invalid_state
not_found
timeout
cancelled
operation_aborted
connection
gatt
protocol
not_supported
backend
internal
backend_assembly
backend_cleanup
resource_busy
invalid_configuration
contract_violation
```

### `原样` — Central / FFI / 观测通道与输入校验直接产生，不经前缀组合（33）

```text
provider
delivery.busy
delivery.owner_retired
delivery.unavailable
invalid_timeout
adapter.owner_retired
adapter.observation_unavailable
companion.presence_owner_retired
companion.presence_observation_unavailable
delivery.pull_busy
delivery.start_failed
delivery.advertisement_overflow
delivery.byte_overflow
delivery.stop_data_overflow
delivery.pending_event_overflow
delivery.detached
delivery.conflicting_start
delivery.value_overflow
delivery.conflicting_source
delivery.snapshot_overflow
delivery.presence_overflow
bond_progress.overflow
bond_progress.owner_retired
bond_progress.connection_lost
central.busy
central.unavailable
central.already_started
central.closed
central.timeout
central.resources_not_zero
central.startup_cleanup_failed
central.retirement_cleanup_failed
central.platform_failure
```

新增 `code` 是允许的（追加）；重命名或删除需要解冻评审。

## 4. 明确不冻结

- marker 字符串、evidence JSON schema、fixture contract/profile、`tools/` 与 recipe、任何 `*_ledger`。
- 场景计划与宿主动作（`tools/rf/plans.py`）：运行期数据，不是 ABI。
- native bundle id / package 名：留到真正对外发布时再核对（D9）。

## 5. 签名

| 项 | 决定 |
|---|---|
| D1 跨语言关闭命名 | 保持本地惯用名 |
| D2 事件读取粒度 | 按能力 pull |
| D3 deadline 表达 | 显式 `timeoutMs` |
| D4 错误 taxonomy | 形状冻结，`code` 只追加 |
| D5 可选字段语义 | 缺省即该分支 |
| D6 平台名类型 | `string` |
| D7 操作模型 | `begin*` / `wait` / `cancel` + 派生 await 层 |
| D8 版本策略 | 开发阶段不承诺兼容 |
| D9 公开包边界 | 冻结包名与入口 |

签署后，任何改动本文件所列形状的 commit 都必须走解冻/评审，而不是 `snapshot-update`。
