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
    GattAccess, GattActivity, Platform, ValueCallbackMode, bleng_contract_version,
};
pub use commands::{
    AdoptPlatformCommand, BleCommand, CancelOperationRequest, ConnectCommand, CreateBondCommand,
    DisconnectCommand, DiscoverGattCommand, InitializeCommand, MtuCommand, PhyCommand,
    QueryDevicesCommand, ReadCharacteristicCommand, ReadDescriptorCommand, ReadRssiCommand,
    RefreshGattCacheCommand, RemoveBondCommand, SetConnectionPriorityCommand,
    SetNotificationsCommand, StartScanCommand, StopScanCommand, WriteCharacteristicCommand,
    WriteDescriptorCommand,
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
    AndroidScanMode, AndroidScanOptions, AndroidScanPhy, BlePhy, BondState, CancelOutcome,
    CodedPhyOption, ConnectionPriority, DEFAULT_BATCH_LIMIT, DeviceQueryKind, DeviceRecord,
    MAX_BATCH_LIMIT, MAX_LOCAL_NAME_BYTES, MAX_MTU, MAX_OPERATION_TIMEOUT_MS,
    MAX_PENDING_IO_PER_CONNECTION, MAX_PLATFORM_ID_BYTES, MAX_SCAN_REPORT_DELAY_MS,
    MAX_SERVICE_UUIDS, MAX_WRITE_VALUE_BYTES, MIN_MTU, ManufacturerDataFilter, MtuInfo,
    NotificationAction, NotificationMode, NotificationModeRequest, PhyInfo, PhyMask, PhyPreference,
    ScanOptions, WriteType, validate_mtu, validate_phy_preference, validate_timeout_ms,
};
