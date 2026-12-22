use bleng_core::{PeripheralId, ScanSessionId};
use objc2_foundation::NSObject;

use super::*;
use objc2_core_bluetooth::CBATTError;

#[test]
fn descriptor_bits_map_to_canonical_properties() {
    let flags = CBCharacteristicProperties::Read
        | CBCharacteristicProperties::WriteWithoutResponse
        | CBCharacteristicProperties::Indicate;
    let mapped = properties(flags);
    assert!(mapped.readable);
    assert!(mapped.writable_without_response);
    assert!(mapped.indicatable);
    assert!(!mapped.writable_with_response);
    assert!(!mapped.notifiable);
}

#[test]
fn adapter_states_collapse_to_the_canonical_four() {
    assert_eq!(
        adapter_state(CBManagerState::PoweredOn),
        AdapterState::PoweredOn
    );
    assert_eq!(
        adapter_state(CBManagerState::PoweredOff),
        AdapterState::PoweredOff
    );
    assert_eq!(
        adapter_state(CBManagerState::Unauthorized),
        AdapterState::Unavailable
    );
    assert_eq!(
        adapter_state(CBManagerState::Unsupported),
        AdapterState::Unavailable
    );
    assert_eq!(
        adapter_state(CBManagerState::Resetting),
        AdapterState::Resetting
    );
}

#[test]
fn authorization_states_keep_their_reason() {
    assert_eq!(
        authorization_state(CBManagerAuthorization::AllowedAlways),
        AuthorizationState::Authorized
    );
    assert_eq!(
        authorization_state(CBManagerAuthorization::Denied),
        AuthorizationState::Denied
    );
    assert_eq!(
        authorization_state(CBManagerAuthorization::Restricted),
        AuthorizationState::Restricted
    );
    assert_eq!(
        authorization_state(CBManagerAuthorization::NotDetermined),
        AuthorizationState::NotDetermined
    );
}

#[test]
fn canonical_uuid_normalizes_16_32_and_128_bit_cbuuids() {
    let short = unsafe { CBUUID::UUIDWithString(&ns_string("180D")) };
    assert_eq!(
        canonical_uuid(&short).value,
        "0000180d-0000-1000-8000-00805f9b34fb"
    );
    let mid = unsafe { CBUUID::UUIDWithString(&ns_string("12345678")) };
    assert_eq!(
        canonical_uuid(&mid).value,
        "12345678-0000-1000-8000-00805f9b34fb"
    );
    let full =
        unsafe { CBUUID::UUIDWithString(&ns_string("FD600000-0000-4000-8000-000000000000")) };
    assert_eq!(
        canonical_uuid(&full).value,
        "fd600000-0000-4000-8000-000000000000"
    );
}

#[test]
fn availability_error_checks_authorization_before_power_state() {
    let denied = availability_error(
        CBManagerState::PoweredOff,
        CBManagerAuthorization::Denied,
        "scan",
    )
    .expect("denied authorization");
    assert_eq!(denied.category, BleErrorCategory::Permission);

    let off = availability_error(
        CBManagerState::PoweredOff,
        CBManagerAuthorization::AllowedAlways,
        "scan",
    )
    .expect("powered off");
    assert_eq!(off.category, BleErrorCategory::AdapterUnavailable);

    assert!(
        availability_error(
            CBManagerState::PoweredOn,
            CBManagerAuthorization::AllowedAlways,
            "scan",
        )
        .is_none()
    );
}

#[test]
fn event_error_maps_cberror_and_cbatt_domains_and_att_code() {
    let cb_cancelled = unsafe {
        NSError::errorWithDomain_code_userInfo(CBErrorDomain, CBError::OperationCancelled.0, None)
    };
    let mapped = event_error(BleErrorCategory::Connection, Some(&cb_cancelled), "ctx");
    assert_eq!(mapped.category, BleErrorCategory::Cancelled);
    let details = mapped.platform_details.as_deref().expect("details");
    assert_eq!(details.platform, Platform::Apple);
    assert_eq!(details.att_code, None);

    let cb_timeout = unsafe {
        NSError::errorWithDomain_code_userInfo(CBErrorDomain, CBError::ConnectionTimeout.0, None)
    };
    assert_eq!(
        event_error(BleErrorCategory::Connection, Some(&cb_timeout), "ctx").category,
        BleErrorCategory::Timeout
    );

    let att_perm = unsafe {
        NSError::errorWithDomain_code_userInfo(
            CBATTErrorDomain,
            CBATTError::InsufficientAuthentication.0,
            None,
        )
    };
    let mapped_att = event_error(BleErrorCategory::Gatt, Some(&att_perm), "ctx");
    assert_eq!(mapped_att.category, BleErrorCategory::Permission);
    let att_details = mapped_att.platform_details.as_deref().expect("details");
    assert_eq!(
        att_details.att_code,
        Some(CBATTError::InsufficientAuthentication.0 as i32)
    );

    let att_unlikely = unsafe {
        NSError::errorWithDomain_code_userInfo(CBATTErrorDomain, CBATTError::UnlikelyError.0, None)
    };
    let mapped_unlikely = event_error(BleErrorCategory::Gatt, Some(&att_unlikely), "ctx");
    assert_eq!(mapped_unlikely.category, BleErrorCategory::Gatt);
    assert_eq!(
        mapped_unlikely
            .platform_details
            .as_deref()
            .and_then(|d| d.att_code),
        Some(14)
    );
}

#[test]
fn descriptor_value_bytes_encodes_data_number_string_and_rejects_unknown() {
    assert_eq!(descriptor_value_bytes(None), None);

    let data = NSData::with_bytes(&[0xde, 0xad]);
    assert_eq!(
        descriptor_value_bytes(Some(data.as_ref())),
        Some(vec![0xde, 0xad])
    );

    let number = NSNumber::new_u16(0x0002);
    assert_eq!(
        descriptor_value_bytes(Some(number.as_ref())),
        Some(vec![0x02, 0x00])
    );

    let text = NSString::from_str("hello");
    assert_eq!(
        descriptor_value_bytes(Some(text.as_ref())),
        Some(b"hello".to_vec())
    );

    let unknown = NSObject::new();
    assert_eq!(descriptor_value_bytes(Some(unknown.as_ref())), None);
}

#[test]
fn advertisement_decodes_services_manufacturer_service_data_and_connectable() {
    let svc_a = unsafe { CBUUID::UUIDWithString(&ns_string("180D")) };
    let svc_b = unsafe { CBUUID::UUIDWithString(&ns_string("180F")) };
    let services = NSArray::from_retained_slice(&[svc_a.clone(), svc_b.clone()]);
    let overflow = NSArray::from_retained_slice(std::slice::from_ref(&svc_a));
    let mfg = NSData::with_bytes(&[0x59, 0x00, 0xaa, 0xbb]);
    let sd_a = NSData::with_bytes(&[0x01]);
    let sd_b = NSData::with_bytes(&[0x02]);
    let service_data_dict = NSDictionary::from_retained_objects(&[&*svc_b, &*svc_a], &[sd_b, sd_a]);
    let name = NSString::from_str("TestPeer");
    let connectable = NSNumber::new_bool(false);

    let dict = unsafe {
        NSDictionary::from_retained_objects(
            &[
                CBAdvertisementDataServiceUUIDsKey,
                CBAdvertisementDataOverflowServiceUUIDsKey,
                CBAdvertisementDataLocalNameKey,
                CBAdvertisementDataManufacturerDataKey,
                CBAdvertisementDataServiceDataKey,
                CBAdvertisementDataIsConnectable,
            ],
            &[
                Retained::cast_unchecked::<AnyObject>(services),
                Retained::cast_unchecked::<AnyObject>(overflow),
                Retained::cast_unchecked::<AnyObject>(name),
                Retained::cast_unchecked::<AnyObject>(mfg),
                Retained::cast_unchecked::<AnyObject>(service_data_dict),
                Retained::cast_unchecked::<AnyObject>(connectable),
            ],
        )
    };
    let rssi = NSNumber::new_i16(-52);
    let obs = advertisement(
        ScanSessionId { value: 3 },
        PeripheralId { value: 9 },
        &dict,
        &rssi,
    );
    assert_eq!(obs.local_name.as_deref(), Some("TestPeer"));
    assert_eq!(obs.rssi, Some(-52));
    assert_eq!(obs.connectable, Some(false));
    assert_eq!(obs.advertised_services.len(), 2);
    assert_eq!(obs.manufacturer_data.len(), 1);
    assert_eq!(obs.manufacturer_data[0].company_id, 0x0059);
    assert_eq!(obs.manufacturer_data[0].payload, vec![0xaa, 0xbb]);
    assert_eq!(obs.service_data.len(), 2);
    assert_eq!(
        obs.service_data[0].service_uuid.value,
        "0000180d-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(obs.service_data[0].payload, vec![0x01]);
    assert_eq!(
        obs.service_data[1].service_uuid.value,
        "0000180f-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(obs.service_data[1].payload, vec![0x02]);
}
