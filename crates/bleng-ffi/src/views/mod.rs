//! Owner-scoped FFI capability views over [`Central`](crate::Central), organized by BLE domain:
//!
//! - [`adapter`]: adapter state stream, device inventory, and identity adoption.
//! - [`companion`]: Android CompanionDeviceManager presence observation.
//! - [`scan`]: bounded scan session, single/batched advertisement stream, stop receipt, and [`CentralPeripheral`].
//! - [`connection`]: connect, disconnect, and retained link-end observation ([`CentralConnection`]).
//! - [`link`]: non-GATT connection-level operations (RSSI, MTU, connection priority, bonding, GATT cache refresh).
//! - [`gatt`]: `GattSessionId`-scoped service discovery with flat value trees and characteristic/descriptor read/write I/O.
//! - [`notification`]: characteristic notification/indication subscription, single/batched pulls, cancel, and disable.

pub(crate) mod adapter;
pub(crate) mod companion;
pub(crate) mod connection;
pub(crate) mod gatt;
pub(crate) mod link;
pub(crate) mod notification;
pub(crate) mod scan;

use std::sync::{Arc, Weak};

use bleng::Bleng;
use bleng_core::{ConnectionId, GattSessionId};

use crate::central::Central;
use crate::failure::{BlengFfiError, SubmitError, unavailable_failure};

pub use adapter::{
    CentralAdapterObservation, CentralDeviceQuery, CentralPlatformAdoption,
    ForeignAdapterObservation, ForeignStreamEndReason,
};
pub use companion::{CentralCompanionPresenceObservation, ForeignCompanionPresenceObservation};
pub use connection::{CentralConnect, CentralConnection, CentralDisconnect, ForeignConnectionEnd};
pub use gatt::{
    CentralDescriptorRead, CentralDescriptorWrite, CentralGattDiscovery, CentralGattSession,
    CentralRead, CentralWrite, ForeignGattCharacteristic, ForeignGattDescriptor,
    ForeignGattService,
};
pub use link::{
    CentralBond, CentralConnectionPriority, CentralMtu, CentralPhy, CentralRefreshGattCache,
    CentralRssi, ForeignBondProgress,
};
pub use notification::{
    CentralNotificationDisable, CentralNotifications, ForeignNotificationBatch,
    ForeignNotificationDeliverySnapshot, ForeignNotificationEndReason,
    ForeignNotificationObservation,
};
pub use scan::{
    CentralPeripheral, CentralScan, CentralScanStop, ForeignScanAdvertisement, ForeignScanBatch,
    ForeignScanDeliverySnapshot, ForeignScanEnd, ForeignScanEndReason, ForeignScanObservation,
};

/// Weak [`Central`] linkage plus the connection identity a capability addresses.
#[derive(Clone)]
pub(crate) struct ConnectionBinding {
    pub(crate) central: Weak<Central>,
    pub(crate) owner_id: u64,
    pub(crate) connection: ConnectionId,
}

impl ConnectionBinding {
    pub(crate) fn submit<T, E>(
        &self,
        f: impl FnOnce(&Arc<Bleng>, ConnectionId) -> Result<T, E>,
    ) -> Result<T, BlengFfiError>
    where
        E: SubmitError,
    {
        let central = self
            .central
            .upgrade()
            .ok_or_else(|| BlengFfiError::from(unavailable_failure()))?;
        central
            .submit(|bleng| f(bleng, self.connection))
            .map_err(BlengFfiError::from)
    }
}

/// Fixed connection + discovery-session addressing shared by every GATT operation on a session.
#[derive(Clone)]
pub(crate) struct GattBinding {
    pub(crate) connection: ConnectionBinding,
    pub(crate) session: GattSessionId,
}

impl GattBinding {
    pub(crate) fn submit<T, E>(
        &self,
        f: impl FnOnce(&Arc<Bleng>, ConnectionId, GattSessionId) -> Result<T, E>,
    ) -> Result<T, BlengFfiError>
    where
        E: SubmitError,
    {
        let session = self.session;
        self.connection
            .submit(|bleng, conn| f(bleng, conn, session))
    }
}
