//! Pure mappings between Java framework values and the canonical contract.
//!
//! Nothing here touches JNI: these are the decisions that must be identical on every ABI, so they
//! are unit-tested on the host.

use blehub::{
    AdapterSnapshot, AdapterState, AndroidScanMode, AndroidScanPhy, AuthorizationState, BondState,
    CharacteristicProperties, ManufacturerData, ServiceData,
};

/// `android.bluetooth.BluetoothAdapter.STATE_OFF`.
pub(crate) const STATE_OFF: i32 = 10;
/// `android.bluetooth.BluetoothAdapter.STATE_TURNING_ON`.
pub(crate) const STATE_TURNING_ON: i32 = 11;
/// `android.bluetooth.BluetoothAdapter.STATE_ON`.
pub(crate) const STATE_ON: i32 = 12;
/// `android.bluetooth.BluetoothAdapter.STATE_TURNING_OFF`.
pub(crate) const STATE_TURNING_OFF: i32 = 13;

/// The adapter's answer, with the two authorizations the canonical snapshot keeps separate.
///
/// A missing adapter is `Unavailable`, not `Unknown`: the framework answered "this device has no
/// Bluetooth adapter", which is a different fact from "it did not answer yet".
pub(crate) fn adapter_snapshot(
    native_state: Option<i32>,
    scan_authorized: bool,
    connection_authorized: bool,
    name: Option<String>,
) -> AdapterSnapshot {
    AdapterSnapshot {
        state: match native_state {
            None => AdapterState::Unavailable,
            Some(value) => adapter_state(value),
        },
        scan_authorization: authorization(scan_authorized),
        connection_authorization: authorization(connection_authorized),
        // A name read without the connect permission is a security exception on the Java side, so
        // the caller reports `None` there; this function only mirrors the answer it was given.
        name,
    }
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
///
/// These are scanner hints, so an unknown mode cannot be "approximated": the caller's own value
/// reaches the platform and the platform decides what it can honour.
pub(crate) fn scan_mode(mode: AndroidScanMode) -> i32 {
    match mode {
        AndroidScanMode::LowPower => 0,
        AndroidScanMode::Balanced => 1,
        AndroidScanMode::LowLatency => 2,
        AndroidScanMode::Opportunistic => 3,
    }
}

/// `android.bluetooth.le.ScanSettings.PHY_LE_*`.
pub(crate) fn scan_phy(phy: AndroidScanPhy) -> i32 {
    match phy {
        AndroidScanPhy::Le1m => 1,
        AndroidScanPhy::Le2m => 2,
        AndroidScanPhy::LeCoded => 3,
    }
}

/// The advertisement's manufacturer sections, decoded from the seam's one-blob encoding.
///
/// Encoding: `[companyId: 2 bytes little-endian][length: 1 byte][payload: length bytes]`, repeated.
/// A truncated tail stops the decode: an entry the peer did not finish sending must not become a
/// shorter value, because that would be a payload the peer never broadcast.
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

/// The platform's bond state, or `None` when the framework reported something this contract has no
/// word for.
///
/// A value outside the three constants is dropped rather than approximated: a state the contract
/// cannot name must never be published as `None` ("not bonded"), which is itself a real answer.
pub(crate) fn bond_state(native: i32) -> Option<BondState> {
    match native {
        BOND_NONE => Some(BondState::None),
        BOND_BONDING => Some(BondState::Bonding),
        BOND_BONDED => Some(BondState::Bonded),
        _ => None,
    }
}

/// A UUID as the seam reports it, in canonical form.
///
/// `UUID.toString()` from the framework is already lowercase hyphenated 128-bit; a value the
/// contract would refuse is kept verbatim rather than dropped, because a discovery is the peer's
/// answer and losing it would hide the peer.
pub(crate) fn uuid(value: &str) -> blehub::BluetoothUuid {
    blehub::BluetoothUuid::canonicalize(value).unwrap_or_else(|| blehub::BluetoothUuid {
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
/// Encoding: `[uuidLength: 1][uuid text][payloadLength: 1][payload]`, repeated — the same shape
/// the manufacturer sections use, because both are "a peer sent a small table and the seam must
/// not decide what it means". A truncated entry stops the decode rather than becoming a shorter
/// payload the peer never broadcast.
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

/// One service in the seam's topology blob, before canonical ids are allocated.
///
/// The seam's `topology(connection)` call is the only thing that reads the framework's attribute
/// tables; splitting it into a UUID, a property mask and two counts per attribute would cross the
/// JNI boundary once per field. The blob is size-prefixed so decoding needs no second round trip.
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

/// Decodes `BleHubSeam.topology`'s encoding (big-endian, size-prefixed).
///
/// `None` means the blob is truncated or malformed. A partial decode is never returned: a
/// half-read table would publish attributes the peer may not have, and "the peer has no GATT" is
/// a different answer from "the seam's value was unreadable".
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
    // A trailing tail means the encoder and this decoder disagree; refuse rather than ignore it.
    reader.exhausted().then_some(decoded)
}

/// One row of the seam's device table, before canonical ids are allocated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceEntry {
    pub(crate) address: String,
    pub(crate) local_name: Option<String>,
    pub(crate) connected: bool,
    pub(crate) bonded: bool,
}

/// `u8` name length meaning "the framework gave no name"; an empty name is length `0`.
const NO_NAME: u8 = 0xFF;
const FLAG_CONNECTED: u8 = 1;
const FLAG_BONDED: u8 = 2;

/// Decodes `BleHubSeam.deviceRecords`'s encoding (big-endian, size-prefixed):
///
/// ```text
/// u16 rows
///   u8  addressLength, address (ASCII)
///   u8  nameLength (0xFF = no name), name (UTF-8)
///   u8  flags (bit0 connected, bit1 bonded)
/// ```
///
/// `None` means the blob is truncated or malformed. The same rule as [`topology`]: a half-read
/// table could hide a device the caller wants to adopt, and "the platform holds nothing" is a
/// different answer from "the seam's value was unreadable".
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

    /// One length-prefixed canonical UUID.
    fn text(&mut self) -> Option<String> {
        let length = usize::from(self.u8()?);
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }

    fn exhausted(&self) -> bool {
        self.offset == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_framework_state_maps_to_the_canonical_one() {
        assert_eq!(adapter_state(STATE_OFF), AdapterState::PoweredOff);
        assert_eq!(adapter_state(STATE_ON), AdapterState::PoweredOn);
        // A transition is not a steady state, so it stays `Unknown` rather than being rounded to
        // the state it is leaving or entering.
        assert_eq!(adapter_state(STATE_TURNING_ON), AdapterState::Unknown);
        assert_eq!(adapter_state(STATE_TURNING_OFF), AdapterState::Unknown);
        assert_eq!(adapter_state(0), AdapterState::Unknown);
        assert_eq!(adapter_state(-1), AdapterState::Unknown);
    }

    #[test]
    fn a_missing_adapter_is_unavailable_not_unknown() {
        let snapshot = adapter_snapshot(None, true, true, None);
        assert_eq!(snapshot.state, AdapterState::Unavailable);
    }

    #[test]
    fn a_bond_state_the_contract_cannot_name_is_dropped() {
        assert_eq!(bond_state(BOND_NONE), Some(BondState::None));
        assert_eq!(bond_state(BOND_BONDING), Some(BondState::Bonding));
        assert_eq!(bond_state(BOND_BONDED), Some(BondState::Bonded));
        // Not `None`: an unknown native value must not read as "not bonded".
        assert_eq!(bond_state(0), None);
        assert_eq!(bond_state(-1), None);
    }

    #[test]
    fn the_two_authorizations_are_kept_separate() {
        let snapshot = adapter_snapshot(Some(STATE_ON), true, false, Some("Radio".to_owned()));
        assert_eq!(snapshot.state, AdapterState::PoweredOn);
        assert_eq!(snapshot.scan_authorization, AuthorizationState::Authorized);
        assert_eq!(
            snapshot.connection_authorization,
            AuthorizationState::Denied
        );
        assert_eq!(snapshot.name.as_deref(), Some("Radio"));
    }

    #[test]
    fn scanner_tuning_keeps_the_callers_choice() {
        assert_eq!(scan_mode(AndroidScanMode::LowPower), 0);
        assert_eq!(scan_mode(AndroidScanMode::Balanced), 1);
        assert_eq!(scan_mode(AndroidScanMode::LowLatency), 2);
        assert_eq!(scan_mode(AndroidScanMode::Opportunistic), 3);
        assert_eq!(scan_phy(AndroidScanPhy::Le1m), 1);
        assert_eq!(scan_phy(AndroidScanPhy::Le2m), 2);
        assert_eq!(scan_phy(AndroidScanPhy::LeCoded), 3);
    }

    #[test]
    fn a_manufacturer_blob_decodes_every_complete_entry() {
        let blob = [
            0x4c, 0x00, 0x02, 0x10, 0x20, // company 0x004c, two bytes
            0x59, 0x00, 0x00, // company 0x0059, empty payload
        ];
        let entries = manufacturer_entries(&blob);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].company_id, 0x004c);
        assert_eq!(entries[0].payload, vec![0x10, 0x20]);
        assert_eq!(entries[1].company_id, 0x0059);
        assert!(entries[1].payload.is_empty());
    }

    #[test]
    fn a_truncated_manufacturer_blob_stops_instead_of_inventing_a_value() {
        // The second entry claims three bytes and carries one.
        let blob = [
            0x4c, 0x00, 0x01, 0xaa, //
            0x59, 0x00, 0x03, 0xbb,
        ];
        let entries = manufacturer_entries(&blob);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].payload, vec![0xaa]);
        // An empty blob is "not reported", not one empty entry.
        assert!(manufacturer_entries(&[]).is_empty());
    }

    #[test]
    fn a_service_data_blob_decodes_every_complete_entry() {
        let mut blob = Vec::new();
        push_uuid(&mut blob, "fe00");
        blob.push(2);
        blob.extend_from_slice(&[0xb1, 0xeb]);
        // A 128-bit UUID takes the whole canonical text.
        push_uuid(&mut blob, "fd600000-0000-4000-8000-000000000000");
        blob.push(0);

        let entries = service_entries(&blob);
        assert_eq!(entries.len(), 2);
        // The short form expands against the Bluetooth base, like every other UUID here.
        assert_eq!(
            entries[0].service_uuid.value,
            "0000fe00-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(entries[0].payload, vec![0xb1, 0xeb]);
        assert_eq!(entries[1].payload, Vec::<u8>::new());
        assert_eq!(
            entries[1].service_uuid.value,
            "fd600000-0000-4000-8000-000000000000"
        );
    }

    #[test]
    fn a_truncated_service_data_blob_stops_instead_of_inventing_a_payload() {
        // Claims a two-byte payload and carries one.
        let mut blob = Vec::new();
        push_uuid(&mut blob, "fe00");
        blob.push(2);
        blob.push(0xb1);
        assert!(service_entries(&blob).is_empty());
        // No service data at all is an empty list, not one empty section.
        assert!(service_entries(&[]).is_empty());
    }

    fn push_uuid(blob: &mut Vec<u8>, uuid: &str) {
        blob.push(uuid.len() as u8);
        blob.extend_from_slice(uuid.as_bytes());
    }

    #[test]
    fn the_framework_property_bits_map_one_to_one() {
        let all = properties(0x02 | 0x04 | 0x08 | 0x10 | 0x20);
        assert_eq!(
            all,
            CharacteristicProperties {
                readable: true,
                writable_with_response: true,
                writable_without_response: true,
                notifiable: true,
                indicatable: true,
            }
        );
        // Extended properties and signed write are not canonical capabilities; they must not leak
        // into one by accident.
        let ext = properties(0x01 | 0x40 | 0x80);
        assert_eq!(
            ext,
            CharacteristicProperties {
                readable: false,
                writable_with_response: false,
                writable_without_response: false,
                notifiable: false,
                indicatable: false,
            }
        );
    }

    #[test]
    fn a_seam_uuid_is_canonicalized() {
        assert_eq!(
            uuid("FFF10000-0000-4000-8000-000000000000").value,
            "fff10000-0000-4000-8000-000000000000"
        );
        assert_eq!(uuid("not-a-uuid").value, "not-a-uuid");
    }

    #[test]
    fn the_topology_blob_decodes_every_attribute_once() {
        // Built exactly as `BleHubSeam.topology` writes it: one service, two characteristics, the
        // second with a CCC descriptor.
        let mut blob = Vec::new();
        blob.extend(1u16.to_be_bytes());
        blob.push(1);
        push_uuid(&mut blob, "fd600000-0000-4000-8000-000000000000");
        blob.extend(2u16.to_be_bytes());
        push_uuid(&mut blob, "fff10000-0000-4000-8000-000000000000");
        blob.extend(0x1au16.to_be_bytes());
        blob.extend(0x0027i32.to_be_bytes());
        blob.extend(0u16.to_be_bytes());
        push_uuid(&mut blob, "fff20000-0000-4000-8000-000000000000");
        blob.extend(0x12u16.to_be_bytes());
        blob.extend(0x0031i32.to_be_bytes());
        blob.extend(1u16.to_be_bytes());
        push_uuid(&mut blob, "00002902-0000-1000-8000-00805f9b34fb");

        let services = topology(&blob).expect("the seam's own shape decodes");
        assert_eq!(services.len(), 1);
        assert!(services[0].primary);
        assert_eq!(services[0].uuid, "fd600000-0000-4000-8000-000000000000");
        let characteristics = &services[0].characteristics;
        assert_eq!(characteristics.len(), 2);
        assert_eq!(characteristics[0].properties, 0x1a);
        assert_eq!(characteristics[0].instance, 0x27);
        assert!(characteristics[0].descriptors.is_empty());
        assert_eq!(characteristics[1].instance, 0x31);
        assert_eq!(
            characteristics[1].descriptors,
            vec!["00002902-0000-1000-8000-00805f9b34fb".to_owned()]
        );
    }

    #[test]
    fn a_truncated_topology_blob_decodes_to_nothing() {
        let mut blob = Vec::new();
        blob.extend(1u16.to_be_bytes());
        blob.push(1);
        push_uuid(&mut blob, "fd600000-0000-4000-8000-000000000000");
        blob.extend(1u16.to_be_bytes());
        push_uuid(&mut blob, "fff10000-0000-4000-8000-000000000000");
        // The property mask is cut in half.
        blob.push(0x1a);
        assert_eq!(topology(&blob), None);

        // An empty table is a *complete* answer: this peer publishes no GATT.
        let empty = 0u16.to_be_bytes();
        assert_eq!(topology(&empty), Some(Vec::new()));

        // A trailing byte means the encoder and decoder disagree, so nothing is published.
        let mut trailing = 0u16.to_be_bytes().to_vec();
        trailing.push(0);
        assert_eq!(topology(&trailing), None);
    }

    fn push_row(blob: &mut Vec<u8>, address: &str, name: Option<&str>, flags: u8) {
        blob.push(address.len() as u8);
        blob.extend_from_slice(address.as_bytes());
        match name {
            Some(name) => {
                blob.push(name.len() as u8);
                blob.extend_from_slice(name.as_bytes());
            }
            None => blob.push(NO_NAME),
        }
        blob.push(flags);
    }

    #[test]
    fn the_device_table_decodes_every_row_once() {
        let mut blob = Vec::new();
        blob.extend(2u16.to_be_bytes());
        push_row(
            &mut blob,
            "AA:BB:CC:DD:EE:01",
            Some("Watch"),
            FLAG_CONNECTED | FLAG_BONDED,
        );
        push_row(&mut blob, "AA:BB:CC:DD:EE:02", None, 0);

        let rows = device_records(&blob).expect("the seam's own shape decodes");
        assert_eq!(
            rows,
            vec![
                DeviceEntry {
                    address: "AA:BB:CC:DD:EE:01".to_owned(),
                    local_name: Some("Watch".to_owned()),
                    connected: true,
                    bonded: true,
                },
                DeviceEntry {
                    address: "AA:BB:CC:DD:EE:02".to_owned(),
                    local_name: None,
                    connected: false,
                    bonded: false,
                },
            ]
        );
    }

    #[test]
    fn a_truncated_device_table_decodes_to_nothing() {
        let mut blob = Vec::new();
        blob.extend(1u16.to_be_bytes());
        push_row(
            &mut blob,
            "AA:BB:CC:DD:EE:01",
            Some("Watch"),
            FLAG_CONNECTED,
        );
        // The row's flags byte is missing.
        blob.pop();
        assert_eq!(device_records(&blob), None);

        // An empty table is a *complete* answer: the platform holds nothing.
        assert_eq!(device_records(&0u16.to_be_bytes()), Some(Vec::new()));
    }
}
