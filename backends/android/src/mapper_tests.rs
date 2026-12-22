use super::*;

#[test]
fn every_framework_state_maps_to_the_canonical_one() {
    assert_eq!(adapter_state(STATE_OFF), AdapterState::PoweredOff);
    assert_eq!(adapter_state(STATE_ON), AdapterState::PoweredOn);
    assert_eq!(adapter_state(STATE_TURNING_ON), AdapterState::Unknown);
    assert_eq!(adapter_state(STATE_TURNING_OFF), AdapterState::Unknown);
    assert_eq!(adapter_state(0), AdapterState::Unknown);
    assert_eq!(adapter_state(-1), AdapterState::Unknown);
}

fn adapter_blob(state: i32, scan: bool, connect: bool, name: Option<&str>) -> Vec<u8> {
    let mut flags = 0u8;
    if scan {
        flags |= 1;
    }
    if connect {
        flags |= 2;
    }
    if name.is_some() {
        flags |= 4;
    }
    let text = name.unwrap_or("");
    let mut blob = Vec::new();
    blob.extend_from_slice(&state.to_be_bytes());
    blob.push(flags);
    blob.extend_from_slice(&(text.len() as u16).to_be_bytes());
    blob.extend_from_slice(text.as_bytes());
    blob
}

#[test]
fn a_missing_adapter_is_unavailable_not_unknown() {
    let blob = adapter_blob(-1, false, false, None);
    let snapshot = adapter_snapshot(&blob).expect("a complete blob");
    assert_eq!(snapshot.state, AdapterState::Unavailable);
}

#[test]
fn a_truncated_adapter_blob_is_unreadable_rather_than_unavailable() {
    let mut blob = adapter_blob(STATE_ON, true, true, Some("Radio"));
    blob.pop();
    assert!(adapter_snapshot(&blob).is_none());
}

#[test]
fn a_bond_state_the_contract_cannot_name_is_dropped() {
    assert_eq!(bond_state(BOND_NONE), Some(BondState::None));
    assert_eq!(bond_state(BOND_BONDING), Some(BondState::Bonding));
    assert_eq!(bond_state(BOND_BONDED), Some(BondState::Bonded));
    assert_eq!(bond_state(0), None);
    assert_eq!(bond_state(-1), None);
}

#[test]
fn the_two_authorizations_are_kept_separate() {
    let blob = adapter_blob(STATE_ON, true, false, Some("Radio"));
    let snapshot = adapter_snapshot(&blob).expect("a complete blob");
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
    assert_eq!(scan_mode(AndroidScanMode::Opportunistic), -1);
    assert_eq!(scan_phy(AndroidScanPhy::Le1m), Some(1));
    assert_eq!(scan_phy(AndroidScanPhy::Le2m), None);
    assert_eq!(scan_phy(AndroidScanPhy::LeCoded), Some(3));
}

#[test]
fn connection_phy_masks_options_and_values_map_to_android_constants() {
    assert_eq!(phy_mask(PhyMask::le_1m()), 1);
    assert_eq!(phy_mask(PhyMask::le_2m()), 2);
    assert_eq!(phy_mask(PhyMask::le_coded()), 4);
    assert_eq!(phy_mask(PhyMask::all()), 7);
    assert_eq!(coded_phy_option(CodedPhyOption::NoPreferred), 0);
    assert_eq!(coded_phy_option(CodedPhyOption::S2), 1);
    assert_eq!(coded_phy_option(CodedPhyOption::S8), 2);
    assert_eq!(decode_phy(1), Some(BlePhy::Le1m));
    assert_eq!(decode_phy(2), Some(BlePhy::Le2m));
    assert_eq!(decode_phy(3), Some(BlePhy::LeCoded));
    assert_eq!(decode_phy(0), None);
    assert_eq!(decode_phy(4), None);
}

#[test]
fn gatt_status_distinguishes_att_and_connection_codes() {
    let unlikely = gatt_status_error(0x0e, true);
    assert_eq!(unlikely.category, BleErrorCategory::Gatt);
    assert_eq!(
        unlikely
            .platform_details
            .as_deref()
            .and_then(|d| d.att_code),
        Some(0x0e)
    );

    let auth = gatt_status_error(0x05, true);
    assert_eq!(auth.category, BleErrorCategory::Permission);
    assert_eq!(
        auth.platform_details.as_deref().and_then(|d| d.att_code),
        Some(0x05)
    );

    let write_denied = gatt_status_error(0x03, true);
    assert_eq!(write_denied.category, BleErrorCategory::Protocol);

    let unsupported = gatt_status_error(0x06, true);
    assert_eq!(unsupported.category, BleErrorCategory::NotSupported);

    // 133 (GATT_ERROR) is not an ATT code.
    let gatt_133 = gatt_status_error(133, true);
    assert_eq!(gatt_133.category, BleErrorCategory::Gatt);
    assert_eq!(
        gatt_133
            .platform_details
            .as_deref()
            .and_then(|d| d.att_code),
        None
    );

    // Connection callbacks never report att_code; HCI 8 is Timeout.
    let timeout = gatt_status_error(8, false);
    assert_eq!(timeout.category, BleErrorCategory::Timeout);
    assert_eq!(
        timeout.platform_details.as_deref().and_then(|d| d.att_code),
        None
    );
    let peer_drop = gatt_status_error(19, false);
    assert_eq!(peer_drop.category, BleErrorCategory::Connection);
    assert_eq!(
        peer_drop
            .platform_details
            .as_deref()
            .and_then(|d| d.att_code),
        None
    );
}

#[test]
fn scan_failed_maps_android_error_codes() {
    assert_eq!(
        scan_failed_error(1).category,
        BleErrorCategory::InvalidState
    );
    assert_eq!(scan_failed_error(3).category, BleErrorCategory::Internal);
    assert_eq!(
        scan_failed_error(4).category,
        BleErrorCategory::NotSupported
    );
    assert_eq!(scan_failed_error(6).category, BleErrorCategory::Backend);
}

#[test]
fn a_manufacturer_blob_decodes_every_complete_entry() {
    let blob = [0x4c, 0x00, 0x02, 0x10, 0x20, 0x59, 0x00, 0x00];
    let entries = manufacturer_entries(&blob);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].company_id, 0x004c);
    assert_eq!(entries[0].payload, vec![0x10, 0x20]);
    assert_eq!(entries[1].company_id, 0x0059);
    assert!(entries[1].payload.is_empty());
}

#[test]
fn a_truncated_manufacturer_blob_stops_instead_of_inventing_a_value() {
    let blob = [0x4c, 0x00, 0x01, 0xaa, 0x59, 0x00, 0x03, 0xbb];
    let entries = manufacturer_entries(&blob);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].payload, vec![0xaa]);
    assert!(manufacturer_entries(&[]).is_empty());
}

#[test]
fn a_service_data_blob_decodes_every_complete_entry() {
    let mut blob = Vec::new();
    push_uuid(&mut blob, "fe00");
    blob.push(2);
    blob.extend_from_slice(&[0xb1, 0xeb]);
    push_uuid(&mut blob, "fd600000-0000-4000-8000-000000000000");
    blob.push(0);

    let entries = service_entries(&blob);
    assert_eq!(entries.len(), 2);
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
    let mut blob = Vec::new();
    push_uuid(&mut blob, "fe00");
    blob.push(2);
    blob.push(0xb1);
    assert!(service_entries(&blob).is_empty());
    assert!(service_entries(&[]).is_empty());
}

#[allow(clippy::too_many_arguments)]
fn advertisement_blob(
    address: &str,
    name: Option<&str>,
    rssi: i16,
    connectable: Option<bool>,
    services: &[&str],
    manufacturer: &[u8],
    service_data: &[u8],
) -> Vec<u8> {
    let mut blob = Vec::new();
    push_text(&mut blob, address);
    match name {
        Some(text) => push_text(&mut blob, text),
        None => blob.push(0xFF),
    }
    blob.extend_from_slice(&rssi.to_be_bytes());
    let flags = match connectable {
        None => 0,
        Some(false) => FLAG_CONNECTABLE_KNOWN,
        Some(true) => FLAG_CONNECTABLE_KNOWN | FLAG_CONNECTABLE,
    };
    blob.push(flags);
    blob.extend_from_slice(&(services.len() as u16).to_be_bytes());
    for service in services {
        push_text(&mut blob, service);
    }
    blob.extend_from_slice(&(manufacturer.len() as u16).to_be_bytes());
    blob.extend_from_slice(manufacturer);
    blob.extend_from_slice(&(service_data.len() as u16).to_be_bytes());
    blob.extend_from_slice(service_data);
    blob
}

#[test]
fn the_advertisement_blob_decodes_every_field_including_explicit_non_connectable() {
    let manufacturer = [0x59, 0x00, 0x02, 0xaa, 0xbb];
    let mut service_data = Vec::new();
    push_text(&mut service_data, "fe00");
    service_data.push(1);
    service_data.push(0x42);
    let blob = advertisement_blob(
        "AA:BB:CC:DD:EE:FF",
        Some("Tester"),
        -47,
        Some(true),
        &["fff00000-0000-4000-8000-000000000000"],
        &manufacturer,
        &service_data,
    );
    let raw = advertisement(&blob).expect("a complete blob");
    assert_eq!(raw.address, "AA:BB:CC:DD:EE:FF");
    assert_eq!(raw.local_name.as_deref(), Some("Tester"));
    assert_eq!(raw.rssi, Some(-47));
    assert_eq!(raw.connectable, Some(true));
    assert_eq!(
        raw.service_uuids,
        vec!["fff00000-0000-4000-8000-000000000000"]
    );
    assert_eq!(raw.manufacturer_data.len(), 1);
    assert_eq!(raw.manufacturer_data[0].company_id, 0x0059);
    assert_eq!(raw.manufacturer_data[0].payload, vec![0xaa, 0xbb]);
    assert_eq!(raw.service_data.len(), 1);
    assert_eq!(
        raw.service_data[0].service_uuid.value,
        "0000fe00-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(raw.service_data[0].payload, vec![0x42]);

    let non_connectable =
        advertisement_blob("AA:BB:CC:DD:EE:FF", None, -80, Some(false), &[], &[], &[]);
    assert_eq!(
        advertisement(&non_connectable).unwrap().connectable,
        Some(false)
    );
}

#[test]
fn an_advertisement_without_a_name_or_optional_sections_is_complete() {
    let blob = advertisement_blob("AA:BB:CC:DD:EE:FF", None, -100, None, &[], &[], &[]);
    let raw = advertisement(&blob).expect("a complete blob");
    assert_eq!(raw.local_name, None);
    assert_eq!(raw.rssi, Some(-100));
    assert_eq!(raw.connectable, None);
    assert!(raw.service_uuids.is_empty());
    assert!(raw.manufacturer_data.is_empty());
    assert!(raw.service_data.is_empty());
}

#[test]
fn a_truncated_advertisement_blob_decodes_to_nothing() {
    let mut blob = advertisement_blob(
        "AA:BB:CC:DD:EE:FF",
        Some("x"),
        -1,
        Some(true),
        &["fff0"],
        &[],
        &[],
    );
    blob.pop();
    assert!(advertisement(&blob).is_none());
}

fn push_text(blob: &mut Vec<u8>, text: &str) {
    blob.push(text.len() as u8);
    blob.extend_from_slice(text.as_bytes());
}

fn push_uuid(blob: &mut Vec<u8>, uuid: &str) {
    push_text(blob, uuid);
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
    blob.push(0x1a);
    assert_eq!(topology(&blob), None);

    let empty = 0u16.to_be_bytes();
    assert_eq!(topology(&empty), Some(Vec::new()));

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
fn the_device_table_decodes_connected_bonded_and_companion_flags() {
    let mut blob = Vec::new();
    blob.extend(3u16.to_be_bytes());
    push_row(
        &mut blob,
        "AA:BB:CC:DD:EE:01",
        Some("Fixture"),
        FLAG_CONNECTED,
    );
    push_row(
        &mut blob,
        "AA:BB:CC:DD:EE:02",
        None,
        FLAG_CONNECTED | FLAG_BONDED,
    );
    push_row(
        &mut blob,
        "AA:BB:CC:DD:EE:03",
        Some("CompanionPeer"),
        FLAG_COMPANION,
    );

    let rows = device_records(&blob).expect("complete table");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].address, "AA:BB:CC:DD:EE:01");
    assert_eq!(rows[0].local_name.as_deref(), Some("Fixture"));
    assert!(rows[0].connected && !rows[0].bonded && !rows[0].companion);
    assert_eq!(rows[1].local_name, None);
    assert!(rows[1].connected && rows[1].bonded && !rows[1].companion);
    assert_eq!(rows[2].address, "AA:BB:CC:DD:EE:03");
    assert_eq!(rows[2].local_name.as_deref(), Some("CompanionPeer"));
    assert!(!rows[2].connected && !rows[2].bonded && rows[2].companion);

    let mut truncated = blob.clone();
    truncated.pop();
    assert!(device_records(&truncated).is_none());
}
