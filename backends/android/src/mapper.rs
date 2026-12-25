//! Pure mappings between Java framework values and the canonical contract.
//!
//! Nothing here touches JNI: these are the decisions that must be identical on every ABI, so they
//! are unit-tested on the host.

use bleng_core::{
    AdapterSnapshot, AdapterState, AndroidScanMode, AndroidScanPhy, AuthorizationState,
    BleErrorCategory, BleEventError, BlePhy, BondState, CharacteristicProperties, CodedPhyOption,
    ManufacturerData, PhyMask, Platform, PlatformErrorDetails, ServiceData,
};

/// `android.bluetooth.BluetoothAdapter.STATE_OFF`.
pub(crate) const STATE_OFF: i32 = 10;
/// `android.bluetooth.BluetoothAdapter.STATE_TURNING_ON`.
pub(crate) const STATE_TURNING_ON: i32 = 11;
/// `android.bluetooth.BluetoothAdapter.STATE_ON`.
pub(crate) const STATE_ON: i32 = 12;
/// `android.bluetooth.BluetoothAdapter.STATE_TURNING_OFF`.
pub(crate) const STATE_TURNING_OFF: i32 = 13;

/// Decodes `BlengSeam.adapterSnapshot`'s encoding (big-endian):
///
/// ```text
/// i32 state (NO_ADAPTER = -1)
/// u8  flags (bit0 scan granted, bit1 connect granted, bit2 name present)
/// u16 nameLength, name bytes (UTF-8)
/// ```
pub(crate) fn adapter_snapshot(blob: &[u8]) -> Option<AdapterSnapshot> {
    const NO_ADAPTER: i32 = -1;
    const FLAG_SCAN_GRANTED: u8 = 1;
    const FLAG_CONNECT_GRANTED: u8 = 2;
    const FLAG_NAME_PRESENT: u8 = 4;
    let mut reader = Blob {
        bytes: blob,
        offset: 0,
    };
    let native_state = reader.i32()?;
    let flags = reader.u8()?;
    let name_length = usize::from(reader.u16()?);
    let name = if flags & FLAG_NAME_PRESENT != 0 {
        Some(String::from_utf8(reader.take(name_length)?.to_vec()).ok()?)
    } else {
        None
    };
    if !reader.exhausted() {
        return None;
    }
    Some(AdapterSnapshot {
        state: if native_state == NO_ADAPTER {
            AdapterState::Unavailable
        } else {
            adapter_state(native_state)
        },
        scan_authorization: authorization(flags & FLAG_SCAN_GRANTED != 0),
        connection_authorization: authorization(flags & FLAG_CONNECT_GRANTED != 0),
        name,
    })
}

pub(crate) fn adapter_state(native: i32) -> AdapterState {
    match native {
        STATE_OFF => AdapterState::PoweredOff,
        STATE_TURNING_ON | STATE_TURNING_OFF => AdapterState::Unknown,
        STATE_ON => AdapterState::PoweredOn,
        _ => AdapterState::Unknown,
    }
}

fn authorization(granted: bool) -> AuthorizationState {
    if granted {
        AuthorizationState::Authorized
    } else {
        AuthorizationState::Denied
    }
}

/// `android.bluetooth.le.ScanSettings.SCAN_MODE_*`.
pub(crate) fn scan_mode(mode: AndroidScanMode) -> i32 {
    match mode {
        AndroidScanMode::LowPower => 0,
        AndroidScanMode::Balanced => 1,
        AndroidScanMode::LowLatency => 2,
        AndroidScanMode::Opportunistic => -1,
    }
}

/// `android.bluetooth.le.ScanSettings.Builder.setPhy(int)`.
///
/// Bluetooth 5 primary advertising channels only support LE 1M (`1`) and LE Coded (`3`).
/// `LE 2M` is valid only for secondary extended packets / connections and is rejected by Android's
/// `ScanSettings.Builder.setPhy()`, so `AndroidScanPhy::Le2m` returns `None`.
pub(crate) fn scan_phy(phy: AndroidScanPhy) -> Option<i32> {
    match phy {
        AndroidScanPhy::Le1m => Some(1),
        AndroidScanPhy::Le2m => None,
        AndroidScanPhy::LeCoded => Some(3),
    }
}

/// `android.bluetooth.BluetoothDevice.PHY_LE_*_MASK`.
pub(crate) fn phy_mask(mask: PhyMask) -> i32 {
    let mut bits = 0;
    if mask.le1m {
        bits |= 1;
    }
    if mask.le2m {
        bits |= 2;
    }
    if mask.le_coded {
        bits |= 4;
    }
    bits
}

/// `android.bluetooth.BluetoothDevice.PHY_OPTION_*`.
pub(crate) fn coded_phy_option(option: CodedPhyOption) -> i32 {
    match option {
        CodedPhyOption::NoPreferred => 0,
        CodedPhyOption::S2 => 1,
        CodedPhyOption::S8 => 2,
    }
}

/// `android.bluetooth.BluetoothDevice.PHY_LE_*` reported by `onPhyRead` / `onPhyUpdate`.
pub(crate) fn decode_phy(native: i32) -> Option<BlePhy> {
    match native {
        1 => Some(BlePhy::Le1m),
        2 => Some(BlePhy::Le2m),
        3 => Some(BlePhy::LeCoded),
        _ => None,
    }
}

/// Maps Android `ScanCallback.SCAN_FAILED_*` error codes to a canonical event error.
pub(crate) fn scan_failed_error(error_code: i32) -> BleEventError {
    let (category, name) = match error_code {
        1 => (
            BleErrorCategory::InvalidState,
            "SCAN_FAILED_ALREADY_STARTED",
        ),
        2 => (
            BleErrorCategory::Backend,
            "SCAN_FAILED_APPLICATION_REGISTRATION_FAILED",
        ),
        3 => (BleErrorCategory::Internal, "SCAN_FAILED_INTERNAL_ERROR"),
        4 => (
            BleErrorCategory::NotSupported,
            "SCAN_FAILED_FEATURE_UNSUPPORTED",
        ),
        5 => (
            BleErrorCategory::Backend,
            "SCAN_FAILED_OUT_OF_HARDWARE_RESOURCES",
        ),
        6 => (
            BleErrorCategory::Backend,
            "SCAN_FAILED_SCANNING_TOO_FREQUENTLY",
        ),
        _ => (BleErrorCategory::Backend, "SCAN_FAILED_UNKNOWN"),
    };
    BleEventError {
        category,
        message: format!("Android LE scan failed ({name}, code {error_code})"),
        platform_details: Some(Box::new(PlatformErrorDetails {
            platform: Platform::Android,
            code: Some(error_code.to_string()),
            name: Some(name.to_owned()),
            message: None,
            status: Some(error_code),
            att_code: None,
        })),
    }
}

/// Maps a non-zero `BluetoothGatt` callback status into a canonical event error.
///
/// Android conflates ATT error codes (0x01..=0x7f, such as `0x0e` Unlikely Error or `0x05`
/// Insufficient Authentication) with HCI/GATT link-level status codes (e.g. `8` connection timeout,
/// `19` peer terminated, `22` local host terminated, `133` GATT_ERROR).
///
/// For ATT attribute operations (`is_att_operation == true`), codes in `0x01..=0x7f` populate
/// `att_code` and map standard ATT error codes to canonical categories (`Permission`, `Protocol`,
/// `NotSupported`, `Gatt`). For connection-level callbacks (`is_att_operation == false`), HCI/GATT
/// status codes are classified under `Connection`/`Timeout` and never set `att_code`.
pub(crate) fn gatt_status_error(status: i32, is_att_operation: bool) -> BleEventError {
    let (category, att_code) = if is_att_operation {
        let is_att = (0x01..=0x7f).contains(&status);
        let category = bleng_backend_kit::att_error_category(status, BleErrorCategory::Gatt);
        (category, is_att.then_some(status))
    } else {
        let category = match status {
            8 => BleErrorCategory::Timeout,
            _ => BleErrorCategory::Connection,
        };
        (category, None)
    };
    BleEventError {
        category,
        message: format!("BluetoothGatt status {status}"),
        platform_details: Some(Box::new(PlatformErrorDetails {
            platform: Platform::Android,
            code: Some(status.to_string()),
            name: None,
            message: None,
            status: Some(status),
            att_code,
        })),
    }
}

/// The advertisement's manufacturer sections, decoded from the seam's one-blob encoding.
///
/// Encoding: `[companyId: 2 bytes little-endian][length: 1 byte][payload: length bytes]`, repeated.
pub(crate) fn manufacturer_entries(blob: &[u8]) -> Vec<ManufacturerData> {
    let mut entries = Vec::new();
    let mut cursor = 0;
    while cursor + 3 <= blob.len() {
        let company_id = u16::from_le_bytes([blob[cursor], blob[cursor + 1]]);
        let length = usize::from(blob[cursor + 2]);
        let start = cursor + 3;
        let Some(end) = start.checked_add(length).filter(|end| *end <= blob.len()) else {
            break;
        };
        entries.push(ManufacturerData {
            company_id,
            payload: blob[start..end].to_vec(),
        });
        cursor = end;
    }
    entries
}

/// `android.bluetooth.BluetoothDevice.BOND_*`.
pub(crate) const BOND_NONE: i32 = 10;
pub(crate) const BOND_BONDING: i32 = 11;
pub(crate) const BOND_BONDED: i32 = 12;

/// The platform's bond state, or `None` when the framework reported an unrecognized value.
pub(crate) fn bond_state(native: i32) -> Option<BondState> {
    match native {
        BOND_NONE => Some(BondState::None),
        BOND_BONDING => Some(BondState::Bonding),
        BOND_BONDED => Some(BondState::Bonded),
        _ => None,
    }
}

/// A UUID as the seam reports it, in canonical form.
pub(crate) fn uuid(value: &str) -> bleng_core::BluetoothUuid {
    bleng_core::BluetoothUuid::canonicalize(value).unwrap_or_else(|| bleng_core::BluetoothUuid {
        value: value.to_owned(),
    })
}

/// `BluetoothGattCharacteristic.PROPERTY_*` bits to the canonical properties.
pub(crate) fn properties(native: i32) -> CharacteristicProperties {
    const READ: i32 = 0x02;
    const WRITE_NO_RESPONSE: i32 = 0x04;
    const WRITE: i32 = 0x08;
    const NOTIFY: i32 = 0x10;
    const INDICATE: i32 = 0x20;
    CharacteristicProperties {
        readable: native & READ != 0,
        writable_with_response: native & WRITE != 0,
        writable_without_response: native & WRITE_NO_RESPONSE != 0,
        notifiable: native & NOTIFY != 0,
        indicatable: native & INDICATE != 0,
    }
}

/// The advertisement's service-data sections, decoded from the seam's one-blob encoding.
///
/// Encoding: `[uuidLength: 1][uuid text][payloadLength: 1][payload]`, repeated.
pub(crate) fn service_entries(blob: &[u8]) -> Vec<ServiceData> {
    let mut entries = Vec::new();
    let mut cursor = 0;
    while cursor + 2 <= blob.len() {
        let uuid_length = usize::from(blob[cursor]);
        let uuid_start = cursor + 1;
        let Some(uuid_end) = uuid_start
            .checked_add(uuid_length)
            .filter(|end| *end < blob.len())
        else {
            break;
        };
        let Ok(text) = std::str::from_utf8(&blob[uuid_start..uuid_end]) else {
            break;
        };
        let payload_length = usize::from(blob[uuid_end]);
        let payload_start = uuid_end + 1;
        let Some(payload_end) = payload_start
            .checked_add(payload_length)
            .filter(|end| *end <= blob.len())
        else {
            break;
        };
        entries.push(ServiceData {
            service_uuid: uuid(text),
            payload: blob[payload_start..payload_end].to_vec(),
        });
        cursor = payload_end;
    }
    entries
}

/// One advertisement as the seam encodes it, before canonical ids are allocated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawAdvertisement {
    pub(crate) address: String,
    pub(crate) local_name: Option<String>,
    pub(crate) rssi: Option<i16>,
    pub(crate) connectable: Option<bool>,
    pub(crate) service_uuids: Vec<String>,
    pub(crate) manufacturer_data: Vec<ManufacturerData>,
    pub(crate) service_data: Vec<ServiceData>,
}

/// `advertisement` flags:
/// - bit0: whether the framework reported a connectable flag at all
/// - bit1: the boolean connectable value when bit0 is set
pub(crate) const FLAG_CONNECTABLE_KNOWN: u8 = 1;
pub(crate) const FLAG_CONNECTABLE: u8 = 2;

/// Decodes `BlengSeam.advertisementBytes`'s encoding (big-endian):
///
/// ```text
/// u8  addressLength, address (ASCII)
/// u8  nameLength (0xFF = absent), name (UTF-8)
/// i16 rssi
/// u8  flags (bit0 connectable known, bit1 connectable value)
/// u16 serviceCount
///   u8 uuidLength, uuid (ASCII)
/// u16 manufacturerLength, manufacturer sections
/// u16 serviceDataLength, service-data sections
/// ```
pub(crate) fn advertisement(blob: &[u8]) -> Option<RawAdvertisement> {
    let mut reader = Blob {
        bytes: blob,
        offset: 0,
    };
    let address = reader.text()?;
    let name_length = reader.u8()?;
    let local_name = if name_length == NO_NAME {
        None
    } else {
        Some(String::from_utf8(reader.take(usize::from(name_length))?.to_vec()).ok()?)
    };
    let rssi = reader.i16()?;
    let flags = reader.u8()?;
    let services = usize::from(reader.u16()?);
    let mut service_uuids = Vec::with_capacity(services);
    for _ in 0..services {
        service_uuids.push(reader.text()?);
    }
    let manufacturer_length = usize::from(reader.u16()?);
    let manufacturer_data = manufacturer_entries(reader.take(manufacturer_length)?);
    let service_data_length = usize::from(reader.u16()?);
    let service_data = service_entries(reader.take(service_data_length)?);
    if !reader.exhausted() {
        return None;
    }
    let connectable =
        (flags & FLAG_CONNECTABLE_KNOWN != 0).then_some(flags & FLAG_CONNECTABLE != 0);
    Some(RawAdvertisement {
        address,
        local_name,
        // Android/HCI reports 127 (0x7F) when RSSI is unavailable; map to None so min_rssi is never bypassed.
        rssi: bleng_backend_kit::scan::normalize_rssi(rssi),
        connectable,
        service_uuids,
        manufacturer_data,
        service_data,
    })
}

/// One service in the seam's topology blob, before canonical ids are allocated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawService {
    pub(crate) uuid: String,
    pub(crate) primary: bool,
    pub(crate) characteristics: Vec<RawCharacteristic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawCharacteristic {
    pub(crate) uuid: String,
    /// `BluetoothGattCharacteristic.PROPERTY_*` bits, unconverted.
    pub(crate) properties: u16,
    /// The framework's per-object id; the only address a characteristic operation can use.
    pub(crate) instance: i32,
    pub(crate) descriptors: Vec<String>,
}

/// Decodes `BlengSeam.topology`'s encoding (big-endian, size-prefixed).
pub(crate) fn topology(blob: &[u8]) -> Option<Vec<RawService>> {
    let mut reader = Blob {
        bytes: blob,
        offset: 0,
    };
    let services = usize::from(reader.u16()?);
    let mut decoded = Vec::new();
    for _ in 0..services {
        let primary = reader.u8()? == 1;
        let uuid = reader.text()?;
        let characteristics = usize::from(reader.u16()?);
        let mut nodes = Vec::new();
        for _ in 0..characteristics {
            let uuid = reader.text()?;
            let properties = reader.u16()?;
            let instance = reader.i32()?;
            let descriptors = usize::from(reader.u16()?);
            let mut descriptor_uuids = Vec::new();
            for _ in 0..descriptors {
                descriptor_uuids.push(reader.text()?);
            }
            nodes.push(RawCharacteristic {
                uuid,
                properties,
                instance,
                descriptors: descriptor_uuids,
            });
        }
        decoded.push(RawService {
            uuid,
            primary,
            characteristics: nodes,
        });
    }
    reader.exhausted().then_some(decoded)
}

/// One row of the seam's device table, before canonical ids are allocated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceEntry {
    pub(crate) address: String,
    pub(crate) local_name: Option<String>,
    pub(crate) connected: bool,
    pub(crate) bonded: bool,
    pub(crate) companion: bool,
}

/// `u8` name length meaning "the framework gave no name"; an empty name is length `0`.
const NO_NAME: u8 = 0xFF;
const FLAG_CONNECTED: u8 = 1;
const FLAG_BONDED: u8 = 2;
const FLAG_COMPANION: u8 = 4;

/// Decodes `BlengSeam.deviceRecords`'s encoding (big-endian, size-prefixed).
pub(crate) fn device_records(blob: &[u8]) -> Option<Vec<DeviceEntry>> {
    let mut reader = Blob {
        bytes: blob,
        offset: 0,
    };
    let rows = usize::from(reader.u16()?);
    let mut decoded = Vec::new();
    for _ in 0..rows {
        let address = reader.text()?;
        let name_length = reader.u8()?;
        let local_name = if name_length == NO_NAME {
            None
        } else {
            Some(String::from_utf8(reader.take(usize::from(name_length))?.to_vec()).ok()?)
        };
        let flags = reader.u8()?;
        decoded.push(DeviceEntry {
            address,
            local_name,
            connected: flags & FLAG_CONNECTED != 0,
            bonded: flags & FLAG_BONDED != 0,
            companion: flags & FLAG_COMPANION != 0,
        });
    }
    reader.exhausted().then_some(decoded)
}

/// A bounds-checked cursor over the seam's blob.
struct Blob<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl Blob<'_> {
    fn take(&mut self, length: usize) -> Option<&[u8]> {
        let end = self.offset.checked_add(length)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i16(&mut self) -> Option<i16> {
        Some(i16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn text(&mut self) -> Option<String> {
        let length = usize::from(self.u8()?);
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }

    fn exhausted(&self) -> bool {
        self.offset == self.bytes.len()
    }
}

#[cfg(test)]
#[path = "mapper_tests.rs"]
mod tests;
