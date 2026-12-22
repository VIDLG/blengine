//! Product-facing BLE operation engine (`Bleng`), observation lanes, and failure taxonomy.

#![deny(unsafe_code)]

mod cleanup;
mod error;
mod facade;
pub mod failure;
pub mod lanes;
pub mod provider;
mod runtime;
mod waiter;

pub use cleanup::{ResourceSnapshot, verify_resource_zero};
pub use error::{
    BlengBusyReason, BlengContractFailure, BlengError, BlengNotReadyReason, BlengResource,
};
pub use facade::{
    AdoptPlatformOperation, Bleng, BondOperation, CancelHandle, CancelOutcome, ConnectOperation,
    DisableNotificationsOperation, DisconnectOperation, DiscoverGattOperation,
    EnableNotificationsOperation, InitializeOperation, MtuOperation, NotificationSubscription,
    Operation, PhyOperation, QueryDevicesOperation, ReadDescriptorOperation, ReadOperation,
    ReadRssiOperation, RefreshGattCacheOperation, ResourceScope, SetConnectionPriorityOperation,
    StartScanOperation, StopScanOperation, WriteDescriptorOperation, WriteOperation,
};
pub use provider::{BackendChoice, ProviderError};
