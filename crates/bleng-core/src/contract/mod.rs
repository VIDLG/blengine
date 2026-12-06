mod advertisement;
mod capabilities;
mod commands;
mod errors;
mod events;
mod facts;
mod gatt;
mod ids;
mod types;

pub use advertisement::{AdvertisementObservation, ManufacturerData, ServiceData};
pub use capabilities::{
    AdapterSnapshot, AdapterState, AuthorizationState, BLENG_CONTRACT_VERSION, BackendCapabilities,
    Platform, bleng_contract_version,
};
pub use commands::{
    AdoptPlatformCommand, BleCommand, CancelOperationRequest, ConnectCommand, CreateBondCommand,
    DisconnectCommand, DiscoverGattCommand, InitializeCommand, MtuCommand, QueryDevicesCommand,
    ReadCharacteristicCommand, ReadDescriptorCommand, ReadRssiCommand, RefreshGattCacheCommand,
    RemoveBondCommand, SetConnectionPriorityCommand, SetNotificationsCommand, StartScanCommand,
    StopScanCommand, WriteCharacteristicCommand, WriteDescriptorCommand,
};
pub use errors::{
    BackendError, BleErrorCategory, BleEventError, CommandDispatchError, PlatformErrorDetails,
};
pub use events::{
    BleEvent, ConnectionState, ConnectionStateResult, NotificationState, ScanStopReason,
    ScanStopResult,
};
pub use facts::{
    CompanionPresence, ConnectionEndReason, FailureDomain, NotificationEndReason, OperationFailure,
    OperationKind,
};
pub use gatt::{
    CharacteristicProperties, GattCharacteristic, GattDatabase, GattDescriptor, GattService,
};
pub use ids::{
    BluetoothUuid, CommandId, ConnectionId, GattCharacteristicId, GattDescriptorId, GattServiceId,
    GattSessionId, PeripheralId, ScanSessionId, SubscriptionId, parse_canonical_u64,
};
pub use types::{
    AndroidScanMode, AndroidScanOptions, AndroidScanPhy, BondState, CancelOutcome,
    ConnectionPriority, DeviceQueryKind, DeviceRecord, MAX_LOCAL_NAME_BYTES, MAX_MTU,
    MAX_PLATFORM_ID_BYTES, MAX_SCAN_REPORT_DELAY_MS, MAX_WRITE_VALUE_BYTES, MIN_MTU,
    ManufacturerDataFilter, MtuInfo, NotificationAction, NotificationMode, NotificationModeRequest,
    ScanOptions, WriteType,
};
