/// Official Flutter FFI integration for BLEngine (`flutter_bleng`).
///
/// Supports Android, iOS, and macOS over the single unified `bleng-ffi` image
/// via `dart:ffi`. Canonical DTOs and enums are re-exported directly from the
/// generated `bleng_core` bindings.
library;

import 'src/generated/bleng_core.dart' as core;

export 'src/generated/bleng_core.dart'
    show
        AdapterSnapshot,
        AdapterState,
        AndroidScanMode,
        AndroidScanOptions,
        AndroidScanPhy,
        AuthorizationState,
        BluetoothUuid,
        BondState,
        CancelOutcome,
        CharacteristicProperties,
        CompanionPresence,
        ConnectionEndReason,
        ConnectionPriority,
        DeviceQueryKind,
        DeviceRecord,
        FailureDomain,
        ManufacturerData,
        ManufacturerDataFilter,
        MtuInfo,
        NotificationEndReason,
        NotificationMode,
        NotificationModeRequest,
        OperationFailure,
        PlatformErrorDetails,
        ScanOptions,
        ServiceData,
        WriteType;

export 'src/facade/adapter.dart'
    show
        BlengAdapterNext,
        BlengAdapterObservation,
        BlengAdapterObservationSubmission;
export 'src/facade/central.dart'
    show
        BlengCentral,
        BlengCentralFactory,
        BlengCloseResult,
        BlengInitializeResult,
        BlengStartupCleanupException,
        createBlengCentral;
export 'src/facade/companion.dart'
    show
        BlengCompanionPresence,
        BlengCompanionPresenceNext,
        BlengCompanionPresenceSubmission;
export 'src/facade/connection.dart'
    show
        BlengConnection,
        BlengConnectionNext,
        BlengDisconnect,
        BlengDisconnectSubmission;
export 'src/facade/errors.dart'
    show
        BlengEnd,
        BlengEndReason,
        BlengFailureInfo,
        BlengOperationException,
        BlengReceipt,
        maxMtu,
        maxTimeoutMs,
        minMtu,
        validateMtu,
        validateTimeoutMs;
export 'src/facade/gatt.dart'
    show
        BlengBond,
        BlengBondProgressResult,
        BlengBondResult,
        BlengBondSubmission,
        BlengDescriptorRead,
        BlengDescriptorReadResult,
        BlengDescriptorReadSubmission,
        BlengDescriptorWrite,
        BlengDescriptorWriteSubmission,
        BlengGattCacheRefresh,
        BlengGattCacheRefreshSubmission,
        BlengGattCharacteristic,
        BlengGattDescriptor,
        BlengGattDiscovery,
        BlengGattDiscoveryResult,
        BlengGattDiscoverySubmission,
        BlengGattService,
        BlengGattSession,
        BlengMtu,
        BlengMtuResult,
        BlengMtuSubmission,
        BlengPriority,
        BlengPrioritySubmission,
        BlengRead,
        BlengReadResult,
        BlengReadSubmission,
        BlengRssi,
        BlengRssiResult,
        BlengRssiSubmission,
        BlengServiceKind,
        BlengSubscription,
        BlengSubscriptionDisable,
        BlengSubscriptionDisableSubmission,
        BlengSubscriptionNext,
        BlengSubscriptionResult,
        BlengSubscriptionSubmission,
        BlengWrite,
        BlengWriteSubmission;
export 'src/facade/inventory.dart'
    show
        BlengDeviceQuery,
        BlengDeviceQueryResult,
        BlengDeviceQuerySubmission,
        BlengPeripheralAdoptSubmission,
        BlengPlatformAdopt,
        BlengPlatformAdoptResult,
        BlengPlatformAdoptSubmission;
export 'src/facade/lifecycle.dart'
    show BlengLifecycleBridge, MethodChannelBlengLifecycleBridge;
export 'src/facade/peripheral.dart'
    show
        BlengConnect,
        BlengConnectResult,
        BlengConnectSubmission,
        BlengPeripheral;
export 'src/facade/scan.dart'
    show
        BlengScan,
        BlengScanAdvertisement,
        BlengScanNext,
        BlengScanStop,
        BlengScanStopSubmission;

/// Alias for `bleng_core`'s `Platform` enum that avoids colliding with `dart:io`'s `Platform`.
typedef BlengPlatform = core.Platform;
