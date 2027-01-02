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
| `bleng-core`（bleng_core · shared DTOs） | 33 个声明 | 33 个声明 | 33 个声明 |
| `bleng`（bleng_ffi · Central & views） | 48 个声明 | 73 个声明 | 73 个声明 |

### `bleng-core` 逐符号

- **rust**（33）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BlePhy`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CodedPhyOption`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`PhyInfo`、`PhyMask`、`PhyPreference`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`
- **kotlin**（33）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BlePhy`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CodedPhyOption`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`PhyInfo`、`PhyMask`、`PhyPreference`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`
- **swift**（33）：`AdapterSnapshot`、`AdapterState`、`AndroidScanMode`、`AndroidScanOptions`、`AndroidScanPhy`、`AuthorizationState`、`BlePhy`、`BluetoothUuid`、`BondState`、`CancelOutcome`、`CharacteristicProperties`、`CodedPhyOption`、`CompanionPresence`、`ConnectionEndReason`、`ConnectionPriority`、`DeviceQueryKind`、`DeviceRecord`、`FailureDomain`、`ManufacturerData`、`ManufacturerDataFilter`、`MtuInfo`、`NotificationEndReason`、`NotificationMode`、`NotificationModeRequest`、`OperationFailure`、`PhyInfo`、`PhyMask`、`PhyPreference`、`Platform`、`PlatformErrorDetails`、`ScanOptions`、`ServiceData`、`WriteType`

### `bleng` 逐符号

- **rust**（48）：`BlengFfiError`、`Central`、`CentralAdapterObservation`、`CentralBond`、`CentralCompanionPresenceObservation`、`CentralConnect`、`CentralConnection`、`CentralConnectionPriority`、`CentralDescriptorRead`、`CentralDescriptorWrite`、`CentralDeviceQuery`、`CentralDisconnect`、`CentralFfiError`、`CentralGattDiscovery`、`CentralGattSession`、`CentralMtu`、`CentralNotificationDisable`、`CentralNotifications`、`CentralPeripheral`、`CentralPhy`、`CentralPlatformAdoption`、`CentralRead`、`CentralRefreshGattCache`、`CentralRssi`、`CentralScan`、`CentralScanStop`、`CentralWrite`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`
- **kotlin**（73）：`BlengFfiException`、`Central`、`CentralAdapterObservation`、`CentralAdapterObservationInterface`、`CentralBond`、`CentralBondInterface`、`CentralCompanionPresenceObservation`、`CentralCompanionPresenceObservationInterface`、`CentralConnect`、`CentralConnectInterface`、`CentralConnection`、`CentralConnectionInterface`、`CentralConnectionPriority`、`CentralConnectionPriorityInterface`、`CentralDescriptorRead`、`CentralDescriptorReadInterface`、`CentralDescriptorWrite`、`CentralDescriptorWriteInterface`、`CentralDeviceQuery`、`CentralDeviceQueryInterface`、`CentralDisconnect`、`CentralDisconnectInterface`、`CentralFfiException`、`CentralGattDiscovery`、`CentralGattDiscoveryInterface`、`CentralGattSession`、`CentralGattSessionInterface`、`CentralInterface`、`CentralMtu`、`CentralMtuInterface`、`CentralNotificationDisable`、`CentralNotificationDisableInterface`、`CentralNotifications`、`CentralNotificationsInterface`、`CentralPeripheral`、`CentralPeripheralInterface`、`CentralPhy`、`CentralPhyInterface`、`CentralPlatformAdoption`、`CentralPlatformAdoptionInterface`、`CentralRead`、`CentralReadInterface`、`CentralRefreshGattCache`、`CentralRefreshGattCacheInterface`、`CentralRssi`、`CentralRssiInterface`、`CentralScan`、`CentralScanInterface`、`CentralScanStop`、`CentralScanStopInterface`、`CentralWrite`、`CentralWriteInterface`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`
- **swift**（73）：`BlengFfiError`、`Central`、`CentralAdapterObservation`、`CentralAdapterObservationProtocol`、`CentralBond`、`CentralBondProtocol`、`CentralCompanionPresenceObservation`、`CentralCompanionPresenceObservationProtocol`、`CentralConnect`、`CentralConnectProtocol`、`CentralConnection`、`CentralConnectionPriority`、`CentralConnectionPriorityProtocol`、`CentralConnectionProtocol`、`CentralDescriptorRead`、`CentralDescriptorReadProtocol`、`CentralDescriptorWrite`、`CentralDescriptorWriteProtocol`、`CentralDeviceQuery`、`CentralDeviceQueryProtocol`、`CentralDisconnect`、`CentralDisconnectProtocol`、`CentralFfiError`、`CentralGattDiscovery`、`CentralGattDiscoveryProtocol`、`CentralGattSession`、`CentralGattSessionProtocol`、`CentralMtu`、`CentralMtuProtocol`、`CentralNotificationDisable`、`CentralNotificationDisableProtocol`、`CentralNotifications`、`CentralNotificationsProtocol`、`CentralPeripheral`、`CentralPeripheralProtocol`、`CentralPhy`、`CentralPhyProtocol`、`CentralPlatformAdoption`、`CentralPlatformAdoptionProtocol`、`CentralProtocol`、`CentralRead`、`CentralReadProtocol`、`CentralRefreshGattCache`、`CentralRefreshGattCacheProtocol`、`CentralRssi`、`CentralRssiProtocol`、`CentralScan`、`CentralScanProtocol`、`CentralScanStop`、`CentralScanStopProtocol`、`CentralWrite`、`CentralWriteProtocol`、`ForeignAdapterObservation`、`ForeignBondProgress`、`ForeignCompanionPresenceObservation`、`ForeignConnectionEnd`、`ForeignGattCharacteristic`、`ForeignGattDescriptor`、`ForeignGattService`、`ForeignNotificationBatch`、`ForeignNotificationDeliverySnapshot`、`ForeignNotificationEndReason`、`ForeignNotificationObservation`、`ForeignOwnerClose`、`ForeignOwnerStart`、`ForeignResourceCount`、`ForeignScanAdvertisement`、`ForeignScanBatch`、`ForeignScanDeliverySnapshot`、`ForeignScanEnd`、`ForeignScanEndReason`、`ForeignScanObservation`、`ForeignStreamEndReason`

## 2. JS / 规格面

### `BlengAdapterObservation.ts`

- `BlengAdapterSnapshotEvent`
- `BlengAdapterEndedEvent`
- `BlengAdapterObservation`
  - `nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent>`
  - `events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent>`
  - `detach(): void`
- 联合/别名：`BlengAdapterEvent`

### `BlengCentral.ts`

- `BlengAdapterSnapshot`
- `BlengDeviceInfo`
- `BlengCentral`
  - `readonly isClosed: boolean`
  - `initialize(): Promise<BlengAdapterSnapshot>`
  - `beginScan(options?: BlengScanOptions): BlengScan`
  - `beginDeviceQuery(kind: BlengDeviceQueryKind, serviceUuids?: string[]): BlengOperation<BlengDeviceInfo[]>`
  - `adoptPeripheral(key: string): BlengPeripheral`
  - `beginAdoptPlatform(platformId: string): BlengOperation<BlengPeripheral>`
  - `beginAdapterObservation(): BlengAdapterObservation`
  - `beginCompanionPresence(): BlengCompanionPresence`
  - `close(): Promise<void>`
- 联合/别名：`BlengAdapterState`、`BlengAuthorizationState`、`BlengDeviceQueryKind`

### `BlengCompanionPresence.ts`

- `BlengCompanionPresenceTransitionEvent`
- `BlengCompanionPresenceEndedEvent`
- `BlengCompanionPresence`
  - `nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent>`
  - `events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent>`
  - `detach(): void`
- 联合/别名：`BlengCompanionPresenceEvent`

### `BlengConnection.ts`

- `BlengConnection`
  - `readonly isConnected: boolean`
  - `readonly localName: string | undefined`
  - `sameConnection(other: BlengConnection): boolean`
  - `beginDisconnect(): BlengOperation<void>`
  - `beginDiscoverGatt(): BlengOperation<BlengGattSession>`
  - `beginReadRssi(): BlengOperation<number>`
  - `beginRequestMtu(mtu: number): BlengOperation<BlengMtuInfo>`
  - `beginQueryMtu(): BlengOperation<BlengMtuInfo>`
  - `beginQueryPhy(): BlengOperation<BlengPhyInfo>`
  - `beginRequestPhy(preference: BlengPhyPreference): BlengOperation<BlengPhyInfo>`
  - `beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void>`
  - `beginBond(pin?: string): BlengBond`
  - `beginRemoveBond(): BlengBond`
  - `beginGattCacheRefresh(): BlengOperation<void>`
  - `awaitEnd(timeoutMs?: number): Promise<BlengEnd>`
- `BlengBondStateProgress`
- `BlengBondEndedProgress`
- `BlengBond`
  - `nextState(timeoutMs?: number): Promise<BlengBondProgress>`
- 联合/别名：`BlengConnectionPriority`、`BlengBondState`、`BlengBondProgress`

### `BlengEnd.ts`

- `BlengEnd`
- 联合/别名：`BlengEndReason`

### `BlengFailure.ts`

- `BlengPlatformDetails`
- `BlengFailureInfo`
- 联合/别名：`BlengFailureDomain`、`BlengPlatform`、`BlengErrorCode`、`BlengCancelOutcome`

### `BlengGatt.ts`

- `BlengCharacteristicProperties`
- `BlengGattDescriptor`
  - `readonly uuid: string`
  - `beginRead(): BlengOperation<Uint8Array>`
  - `beginWrite(value: Uint8Array): BlengOperation<void>`
- `BlengGattSession`
  - `readonly services: BlengGattService[]`
  - `sameSession(other: BlengGattSession): boolean`
  - `awaitInvalidated(timeoutMs?: number): Promise<void>`
- `BlengGattService`
  - `readonly uuid: string`
  - `readonly kind: BlengServiceKind`
  - `readonly characteristics: BlengGattCharacteristic[]`
- `BlengGattCharacteristic`
  - `readonly uuid: string`
  - `readonly properties: BlengCharacteristicProperties`
  - `readonly descriptors: BlengGattDescriptor[]`
  - `beginRead(): BlengOperation<Uint8Array>`
  - `beginWrite(value: Uint8Array, writeType: BlengWriteType): BlengOperation<void>`
  - `beginSubscription(mode?: BlengNotificationModeRequest): BlengSubscription`
- `BlengMtuInfo`
- `BlengPhyMask`
- `BlengPhyPreference`
- `BlengPhyInfo`
- 联合/别名：`BlengWriteType`、`BlengServiceKind`、`BlengBlePhy`、`BlengCodedPhyOption`

### `BlengOperation.ts`

- `BlengEventsOptions`
- `BlengOperation`
  - `wait(timeoutMs?: number): Promise<T>`
  - `cancel(): Promise<BlengCancelOutcome>`

### `BlengScan.ts`

- `BlengScanOptions`
- `BlengAndroidScanOptions`
- `BlengManufacturerDataFilter`
- `BlengManufacturerData`
- `BlengServiceData`
- `BlengPeripheral`
  - `readonly key: string`
  - `readonly localName: string | undefined`
  - `samePeripheral(other: BlengPeripheral): boolean`
  - `beginConnect(): BlengOperation<BlengConnection>`
  - `beginAutoConnect(): BlengOperation<BlengConnection>`
- `BlengScanAdvertisement`
- `BlengScanAdvertisementEvent`
- `BlengScanEndedEvent`
- `BlengScan`
  - `readonly isScanning: boolean`
  - `waitUntilStarted(timeoutMs?: number): Promise<void>`
  - `cancelStart(): Promise<BlengCancelOutcome>`
  - `nextEvent(timeoutMs?: number): Promise<BlengScanEvent>`
  - `events(options?: BlengEventsOptions): AsyncIterable<BlengScanEvent>`
  - `beginStop(): BlengOperation<void>`
  - `detach(): void`
- 联合/别名：`BlengAndroidScanMode`、`BlengAndroidScanPhy`、`BlengScanEvent`

### `BlengSubscription.ts`

- `BlengSubscription`
  - `waitUntilEnabled(timeoutMs?: number): Promise<BlengNotificationMode | undefined>`
  - `cancelEnable(): Promise<BlengCancelOutcome>`
  - `nextEvent(timeoutMs?: number): Promise<BlengSubscriptionEvent>`
  - `events(options?: BlengEventsOptions): AsyncIterable<BlengSubscriptionEvent>`
  - `beginDisable(): BlengOperation<void>`
  - `detach(): void`
- `BlengSubscriptionValueEvent`
- `BlengSubscriptionEndedEvent`
- 联合/别名：`BlengNotificationModeRequest`、`BlengNotificationMode`、`BlengSubscriptionEvent`

入口标识（D9）：包名 `@blengine/react-native`、`createBlengCentral()`、
`getBlengCentral()`、`BlengProvider`、`BlengCentral`。
JS 便利面（`src/index.ts` 的非规格再导出，冻结时一并算）：
- `./operation`（D7 的 async/await 派生层）：`DEFAULT_OPERATION_TIMEOUT_MS`、`AbortSignalLike`、`BlengRunOptions`、`BlengOperationError`、`isBlengError`、`isBlengTimeout`、`run`
- `./reason`：`BLENG_ERROR_CODES`、`failureReason`
- `./central`：`closeBlengCentral`、`createBlengCentral`、`getBlengCentral`
- `./share`：`shareLane`、`ShareableLane`、`SharedLane`、`ShareLaneOptions`
- `./watch`：`watchAdapter`、`watchEnd`、`StopWatching`
- `./provider`：`BlengProvider`、`useBlengCentral`

## 3. 失败 `code` 空间（D4：只允许追加）

一个 `code` 只有在下列四种组合下才是 wire 字符串，所以按**形状**分组：同一形状内的
字面量就是全部可选值。
两端的错误映射不做二次命名，桥级仅额外产生 `bridge_failure`。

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

### `<path>.<code>` — ble_failure / gate_failure，path ∈ `ble`、`bleng.operation`、`bleng.assembly`、`bleng.cleanup`、`provider`（18）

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

### `原样` — Central / FFI / 观测通道与输入校验直接产生，不经前缀组合（42）

```text
invalid_timeout
invalid_mtu
invalid_phy
provider
delivery.busy
delivery.owner_retired
delivery.unavailable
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
delivery.unexpected_started
invalid_id
invalid_platform_id
invalid_peripheral_key
invalid_scan_options
scan.start_not_observed
notification.subscription_unknown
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
| D6 平台名类型 | `BlengPlatform`（已知平台字面量联合 + 前向兼容字符串） |
| D7 操作模型 | `begin*` / `wait` / `cancel` + 派生 await 层 |
| D8 版本策略 | 开发阶段不承诺兼容 |
| D9 公开包边界 | 冻结包名与入口 |

签署后，任何改动本文件所列形状的 commit 都必须走解冻/评审，而不是 `snapshot-update`。
