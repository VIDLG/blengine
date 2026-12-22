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
        BlePhy,
        BondState,
        CancelOutcome,
        CharacteristicProperties,
        CodedPhyOption,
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
        PhyInfo,
        PhyMask,
        PhyPreference,
        PlatformErrorDetails,
        WriteType;

export 'src/facade/adapter.dart'
    show
        BlengAdapterEnded,
        BlengAdapterEvent,
        BlengAdapterObservation,
        BlengAdapterSnapshotEvent;
export 'src/facade/central.dart'
    show BlengCentral, BlengStartupCleanupException, createBlengCentral;
export 'src/facade/companion.dart'
    show
        BlengCompanionPresence,
        BlengCompanionPresenceChanged,
        BlengCompanionPresenceEnded,
        BlengCompanionPresenceEvent;
export 'src/facade/connection.dart' show BlengConnection;
export 'src/facade/errors.dart'
    show
        BlengEnd,
        BlengEndReason,
        BlengFailureInfo,
        BlengOperation,
        BlengOperationException,
        defaultOperationTimeout,
        defaultStreamPollTimeout;
export 'src/facade/gatt.dart'
    show
        BlengBond,
        BlengBondEndedProgress,
        BlengBondProgress,
        BlengBondStateProgress,
        BlengGattCharacteristic,
        BlengGattDescriptor,
        BlengGattService,
        BlengGattSession,
        BlengServiceKind,
        BlengSubscription,
        BlengSubscriptionEnded,
        BlengSubscriptionEvent,
        BlengSubscriptionValue;
export 'src/facade/lifecycle.dart'
    show BlengLifecycleBridge, MethodChannelBlengLifecycleBridge;
export 'src/facade/peripheral.dart' show BlengPeripheral;
export 'src/facade/scan.dart'
    show
        BlengScan,
        BlengScanAdvertisement,
        BlengScanEnded,
        BlengScanEvent,
        BlengScanOptions,
        BlengServiceData;

/// Alias for `bleng_core`'s `Platform` enum that avoids colliding with `dart:io`'s `Platform`.
typedef BlengPlatform = core.Platform;
