use super::{
    BluetoothUuid, CommandDispatchError, CommandId, ConnectionId, ConnectionPriority,
    DeviceQueryKind, GattCharacteristicId, GattDescriptorId, GattSessionId, MAX_PLATFORM_ID_BYTES,
    MAX_WRITE_VALUE_BYTES, NotificationAction, PeripheralId, PhyPreference, ScanOptions,
    ScanSessionId, SubscriptionId, WriteType, types::canonicalize_service_uuids,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CancelOperationRequest {
    /// Existing command identity; cancellation has no independent lifecycle.
    pub target_command_id: CommandId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitializeCommand {
    pub command_id: CommandId,
}

/// Resolves one platform identity into this backend's own peripheral id without scanning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdoptPlatformCommand {
    pub command_id: CommandId,
    /// The platform's own identity for one peer, as an inventory record reported it.
    pub platform_id: String,
}

impl AdoptPlatformCommand {
    pub(crate) fn validated(mut self) -> Result<Self, CommandDispatchError> {
        self.platform_id = self.platform_id.trim().to_owned();
        if self.platform_id.is_empty() {
            return Err(CommandDispatchError::InvalidRequest {
                detail: "the platform identity is empty".to_owned(),
            });
        }
        if self.platform_id.len() > MAX_PLATFORM_ID_BYTES {
            return Err(CommandDispatchError::InvalidRequest {
                detail: format!(
                    "the platform identity exceeds {MAX_PLATFORM_ID_BYTES} UTF-8 bytes"
                ),
            });
        }
        Ok(self)
    }
}

/// One bounded system-inventory query.
///
/// Apple's connected query requires at least one service UUID and has no bonded or companion
/// inventory; Android accepts all kinds and ignores `service_uuids`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryDevicesCommand {
    pub command_id: CommandId,
    pub kind: DeviceQueryKind,
    pub service_uuids: Vec<BluetoothUuid>,
}

impl QueryDevicesCommand {
    pub(crate) fn validated(mut self) -> Result<Self, CommandDispatchError> {
        canonicalize_service_uuids(&mut self.service_uuids)?;
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartScanCommand {
    pub command_id: CommandId,
    pub scan_session_id: ScanSessionId,
    pub options: ScanOptions,
}

impl StartScanCommand {
    pub(crate) fn validated(mut self) -> Result<Self, CommandDispatchError> {
        self.options = self.options.validated()?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopScanCommand {
    pub command_id: CommandId,
    pub scan_session_id: ScanSessionId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub peripheral_id: PeripheralId,
    /// Ask the platform to establish the link whenever the peer becomes available, instead of a
    /// one-shot connect attempt.
    ///
    /// Both current platforms express this by **waiting** rather than retrying: Android passes
    /// `autoConnect = true` to `connectGatt`, and CoreBluetooth's `connect` stays pending until the
    /// peripheral is connectable. Neither promises a reconnect *after* the link ended — a connection
    /// id is terminal here, and a peer that returns later needs a new connect. (Apple's
    /// `CBConnectPeripheralOptionEnableAutoReconnect` is a post-link extension this contract does not
    /// model, so it is not used.) A backend that has only a time-limited attempt refuses the command
    /// with `CommandDispatchError::NotSupported` rather than silently connecting once.
    pub auto_connect: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisconnectCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscoverGattCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadCharacteristicCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub characteristic_id: GattCharacteristicId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteCharacteristicCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub characteristic_id: GattCharacteristicId,
    pub value: Vec<u8>,
    pub write_type: WriteType,
}

fn validate_write_value(value: &[u8]) -> Result<(), CommandDispatchError> {
    if value.len() > MAX_WRITE_VALUE_BYTES {
        return Err(CommandDispatchError::InvalidRequest {
            detail: format!(
                "value contains {} bytes; maximum is {MAX_WRITE_VALUE_BYTES}",
                value.len()
            ),
        });
    }
    Ok(())
}

impl WriteCharacteristicCommand {
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        validate_write_value(&self.value)?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetNotificationsCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub subscription_id: SubscriptionId,
    pub characteristic_id: GattCharacteristicId,
    pub action: NotificationAction,
}

/// Reads one discovered descriptor. Descriptors are addressed through the characteristic that owns
/// them so a stale topology cannot address a replacement attribute by bare ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadDescriptorCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub characteristic_id: GattCharacteristicId,
    pub descriptor_id: GattDescriptorId,
}

/// Writes one discovered descriptor. `WriteType` is absent: descriptor writes are always ATT
/// requests with a response, so there is no with/without-response choice to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteDescriptorCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub characteristic_id: GattCharacteristicId,
    pub descriptor_id: GattDescriptorId,
    pub value: Vec<u8>,
}

impl WriteDescriptorCommand {
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        validate_write_value(&self.value)?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadRssiCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
}

/// One bounded MTU query or request. `request: None` asks for the current values; `Some(mtu)` asks
/// the platform to negotiate that MTU where the platform supports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtuCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub request: Option<u16>,
}

impl MtuCommand {
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        if let Some(mtu) = self.request {
            super::validate_mtu(mtu).map_err(|failure| CommandDispatchError::InvalidRequest {
                detail: failure.message,
            })?;
        }
        Ok(self)
    }
}

/// One bounded connection PHY query or preference update. `request: None` queries the active
/// TX/RX PHY (`readPhy`); `Some(preference)` requests the platform to negotiate a preferred PHY
/// (`setPreferredPhy`) where supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhyCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub request: Option<PhyPreference>,
}

impl PhyCommand {
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        if let Some(ref pref) = self.request {
            super::validate_phy_preference(pref).map_err(|failure| {
                CommandDispatchError::InvalidRequest {
                    detail: failure.message,
                }
            })?;
        }
        Ok(self)
    }
}

/// One bounded connection-priority request.
///
/// A successful terminal only means the platform accepted the request. It is not proof that the
/// controller applied it: platforms do not report the effective scheduling back to the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetConnectionPriorityCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub priority: ConnectionPriority,
}

/// Longest numeric PIN the platform accepts for programmatic pairing. A PIN is a caller-supplied
/// secret, so the only thing this contract can check is its shape.
const MAX_BOND_PIN_DIGITS: usize = 16;

/// One bounded bond (pairing) request on an existing connection.
///
/// Platforms that cannot initiate bonding reject this command with
/// `CommandDispatchError::NotSupported` instead of silently pretending the peer is bonded.
///
/// `pin` is only the platform's **numeric PIN pairing** input: 1 to 16 ASCII digits. It is never
/// logged, and `None` leaves the system pairing UI in charge. Platforms without a programmatic PIN
/// (iOS) still reject the whole command; a passkey/consent prompt is never auto-answered by a
/// library.
#[derive(Clone, PartialEq, Eq)]
pub struct CreateBondCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
    pub pin: Option<String>,
}

impl std::fmt::Debug for CreateBondCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateBondCommand")
            .field("command_id", &self.command_id)
            .field("connection_id", &self.connection_id)
            .field("pin", &self.pin.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl CreateBondCommand {
    /// Rejects a PIN shape no platform can consume, before it reaches any backend.
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        if let Some(pin) = &self.pin
            && (pin.is_empty()
                || pin.len() > MAX_BOND_PIN_DIGITS
                || !pin.bytes().all(|digit| digit.is_ascii_digit()))
        {
            return Err(CommandDispatchError::InvalidRequest {
                detail: format!("pin must be 1 to {MAX_BOND_PIN_DIGITS} ASCII digits"),
            });
        }
        Ok(self)
    }
}

/// One bounded bond-removal request on an existing connection.
///
/// Success is the platform-reported `None` bond state. Platforms that cannot remove a bond reject
/// this command with `CommandDispatchError::NotSupported` instead of silently claiming success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoveBondCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
}

/// One bounded request to invalidate the platform's cached GATT topology for a connection.
///
/// Success only means the platform accepted the refresh. The engine also drops its previously
/// discovered topology for this connection, so old GATT-session capabilities fail and the caller
/// must rediscover. Platforms without a cache control reject this command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefreshGattCacheCommand {
    pub command_id: CommandId,
    pub connection_id: ConnectionId,
}

macro_rules! define_ble_command {
    ($($variant:ident($ty:ty)),+ $(,)?) => {
        /// Every fire-and-forget BLE command dispatched across [`crate::BleBackend::dispatch`].
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum BleCommand {
            $($variant($ty),)+
        }

        impl BleCommand {
            pub fn command_id(&self) -> CommandId {
                match self {
                    $(Self::$variant(command) => command.command_id,)+
                }
            }
        }

        $(
            impl From<$ty> for BleCommand {
                fn from(command: $ty) -> Self {
                    Self::$variant(command)
                }
            }
        )+
    };
}

define_ble_command!(
    Initialize(InitializeCommand),
    QueryDevices(QueryDevicesCommand),
    AdoptPlatform(AdoptPlatformCommand),
    StartScan(StartScanCommand),
    StopScan(StopScanCommand),
    Connect(ConnectCommand),
    Disconnect(DisconnectCommand),
    DiscoverGatt(DiscoverGattCommand),
    ReadCharacteristic(ReadCharacteristicCommand),
    WriteCharacteristic(WriteCharacteristicCommand),
    ReadDescriptor(ReadDescriptorCommand),
    WriteDescriptor(WriteDescriptorCommand),
    SetNotifications(SetNotificationsCommand),
    ReadRssi(ReadRssiCommand),
    Mtu(MtuCommand),
    Phy(PhyCommand),
    SetConnectionPriority(SetConnectionPriorityCommand),
    CreateBond(CreateBondCommand),
    RemoveBond(RemoveBondCommand),
    RefreshGattCache(RefreshGattCacheCommand),
);

impl BleCommand {
    pub(crate) fn validated(self) -> Result<Self, CommandDispatchError> {
        match self {
            Self::QueryDevices(command) => Ok(Self::QueryDevices(command.validated()?)),
            Self::AdoptPlatform(command) => Ok(Self::AdoptPlatform(command.validated()?)),
            Self::StartScan(command) => Ok(Self::StartScan(command.validated()?)),
            Self::WriteCharacteristic(command) => {
                Ok(Self::WriteCharacteristic(command.validated()?))
            }
            Self::WriteDescriptor(command) => Ok(Self::WriteDescriptor(command.validated()?)),
            Self::Mtu(command) => Ok(Self::Mtu(command.validated()?)),
            Self::Phy(command) => Ok(Self::Phy(command.validated()?)),
            Self::CreateBond(command) => Ok(Self::CreateBond(command.validated()?)),
            other => Ok(other),
        }
    }
}

#[cfg(test)]
#[path = "../tests/commands_tests.rs"]
mod tests;
