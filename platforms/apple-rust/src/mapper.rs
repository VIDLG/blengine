//! CoreBluetooth value and failure mapping.
//!
//! Everything here is a pure projection of a native value into the canonical contract. It mirrors
//! the Swift backend's mapping so a scene sees the same bytes, categories and UUID spellings when
//! the backend underneath changes.

use blehub::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleErrorCategory, BleEventError,
    BluetoothUuid, CharacteristicProperties, ManufacturerData, Platform, PlatformErrorDetails,
    ServiceData,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_bluetooth::{
    CBATTError, CBATTErrorDomain, CBAdvertisementDataIsConnectable,
    CBAdvertisementDataLocalNameKey, CBAdvertisementDataManufacturerDataKey,
    CBAdvertisementDataOverflowServiceUUIDsKey, CBAdvertisementDataServiceDataKey,
    CBAdvertisementDataServiceUUIDsKey, CBCharacteristicProperties, CBError, CBErrorDomain,
    CBManagerAuthorization, CBManagerState, CBUUID,
};
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSString, NSUUID};

const BLUETOOTH_BASE_UUID_SUFFIX: &str = "-0000-1000-8000-00805f9b34fb";

pub(crate) fn ns_string(value: &str) -> Retained<NSString> {
    NSString::from_str(value)
}

pub(crate) fn ns_uuid_string(uuid: &NSUUID) -> String {
    uuid.UUIDString().to_string().to_lowercase()
}

pub(crate) fn cb_uuid(value: &BluetoothUuid) -> Retained<CBUUID> {
    unsafe { CBUUID::UUIDWithString(&ns_string(&value.value)) }
}

/// The canonical 128-bit spelling of a native UUID.
///
/// CoreBluetooth hands back 2-, 4- or 16-byte attribute values; the canonical form is the
/// Bluetooth base UUID with those bytes in the leading fields.
pub(crate) fn canonical_uuid(uuid: &CBUUID) -> BluetoothUuid {
    let bytes = unsafe { uuid.data() }.to_vec();
    let value = match bytes.len() {
        2 => format!(
            "0000{:02x}{:02x}{BLUETOOTH_BASE_UUID_SUFFIX}",
            bytes[0], bytes[1]
        ),
        4 => format!(
            "{:02x}{:02x}{:02x}{:02x}{BLUETOOTH_BASE_UUID_SUFFIX}",
            bytes[0], bytes[1], bytes[2], bytes[3]
        ),
        16 => {
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            format!(
                "{}-{}-{}-{}-{}",
                &hex[0..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            )
        }
        _ => unsafe { uuid.UUIDString() }.to_string().to_lowercase(),
    };
    BluetoothUuid { value }
}

pub(crate) fn properties(value: CBCharacteristicProperties) -> CharacteristicProperties {
    CharacteristicProperties {
        readable: value.contains(CBCharacteristicProperties::Read),
        writable_with_response: value.contains(CBCharacteristicProperties::Write),
        writable_without_response: value.contains(CBCharacteristicProperties::WriteWithoutResponse),
        notifiable: value.contains(CBCharacteristicProperties::Notify),
        indicatable: value.contains(CBCharacteristicProperties::Indicate),
    }
}

pub(crate) fn adapter_state(state: CBManagerState) -> AdapterState {
    if state == CBManagerState::PoweredOn {
        AdapterState::PoweredOn
    } else if state == CBManagerState::PoweredOff {
        AdapterState::PoweredOff
    } else if state == CBManagerState::Unsupported || state == CBManagerState::Unauthorized {
        AdapterState::Unavailable
    } else {
        AdapterState::Unknown
    }
}

pub(crate) fn authorization_state(authorization: CBManagerAuthorization) -> AuthorizationState {
    if authorization == CBManagerAuthorization::AllowedAlways {
        AuthorizationState::Authorized
    } else if authorization == CBManagerAuthorization::Denied {
        AuthorizationState::Denied
    } else if authorization == CBManagerAuthorization::Restricted {
        AuthorizationState::Restricted
    } else {
        AuthorizationState::NotDetermined
    }
}

pub(crate) fn adapter_snapshot(
    state: CBManagerState,
    authorization: CBManagerAuthorization,
) -> AdapterSnapshot {
    let authorization = authorization_state(authorization);
    AdapterSnapshot {
        state: adapter_state(state),
        scan_authorization: authorization,
        connection_authorization: authorization,
        name: None,
    }
}

/// Whether a scan or connection may start, and the typed reason when it may not.
pub(crate) fn availability_error(
    state: CBManagerState,
    authorization: CBManagerAuthorization,
    operation: &str,
) -> Option<BleEventError> {
    if authorization != CBManagerAuthorization::AllowedAlways {
        return Some(BleEventError {
            category: BleErrorCategory::Permission,
            message: format!("CoreBluetooth {operation} authorization is not allowed"),
            platform_details: None,
        });
    }
    if state != CBManagerState::PoweredOn {
        return Some(BleEventError {
            category: BleErrorCategory::AdapterUnavailable,
            message: "CoreBluetooth adapter is not powered on".to_owned(),
            platform_details: None,
        });
    }
    None
}

pub(crate) fn connection_error(
    error: Option<&objc2_foundation::NSError>,
    context: &str,
) -> BleEventError {
    event_error(BleErrorCategory::Connection, error, context)
}

pub(crate) fn gatt_error(
    error: Option<&objc2_foundation::NSError>,
    context: &str,
) -> BleEventError {
    event_error(BleErrorCategory::Gatt, error, context)
}

pub(crate) fn internal_error(context: &str) -> BleEventError {
    event_error(BleErrorCategory::Internal, None, context)
}

pub(crate) fn cancelled_error(context: &str) -> BleEventError {
    event_error(BleErrorCategory::Cancelled, None, context)
}

pub(crate) fn event_error(
    category: BleErrorCategory,
    error: Option<&objc2_foundation::NSError>,
    context: &str,
) -> BleEventError {
    let platform_details = error.map(|error| {
        let domain = error.domain();
        let code = error.code();
        let status = code.clamp(i32::MIN as isize, i32::MAX as isize) as i32;
        let is_att = domain.to_string() == unsafe { CBATTErrorDomain }.to_string();
        Box::new(PlatformErrorDetails {
            platform: Platform::Apple,
            code: Some(code.to_string()),
            name: Some(domain.to_string()),
            message: Some(error.localizedDescription().to_string()),
            status: Some(status),
            att_code: is_att.then_some(status),
        })
    });
    BleEventError {
        category: mapped_category(error, category),
        message: context.to_owned(),
        platform_details,
    }
}

fn mapped_category(
    error: Option<&objc2_foundation::NSError>,
    fallback: BleErrorCategory,
) -> BleErrorCategory {
    let Some(error) = error else {
        return fallback;
    };
    let domain = error.domain().to_string();
    let code = error.code();
    if domain == unsafe { CBErrorDomain }.to_string() {
        let code = CBError(code);
        if code == CBError::OperationCancelled {
            return BleErrorCategory::Cancelled;
        }
        if code == CBError::ConnectionTimeout || code == CBError::EncryptionTimedOut {
            return BleErrorCategory::Timeout;
        }
        if code == CBError::OperationNotSupported {
            return BleErrorCategory::NotSupported;
        }
        if code == CBError::InvalidParameters || code == CBError::InvalidHandle {
            return BleErrorCategory::Protocol;
        }
        return fallback;
    }
    if domain == unsafe { CBATTErrorDomain }.to_string() {
        let code = CBATTError(code);
        if code == CBATTError::RequestNotSupported {
            return BleErrorCategory::NotSupported;
        }
        if code == CBATTError::InsufficientAuthentication
            || code == CBATTError::InsufficientAuthorization
            || code == CBATTError::InsufficientEncryption
            || code == CBATTError::InsufficientEncryptionKeySize
        {
            return BleErrorCategory::Permission;
        }
        if code == CBATTError::InvalidHandle
            || code == CBATTError::ReadNotPermitted
            || code == CBATTError::WriteNotPermitted
            || code == CBATTError::InvalidPdu
            || code == CBATTError::InvalidOffset
            || code == CBATTError::AttributeNotFound
            || code == CBATTError::AttributeNotLong
            || code == CBATTError::InvalidAttributeValueLength
            || code == CBATTError::UnsupportedGroupType
        {
            return BleErrorCategory::Protocol;
        }
        return fallback;
    }
    fallback
}

/// One platform-normalized advertisement observation.
pub(crate) fn advertisement(
    scan_session_id: blehub::ScanSessionId,
    peripheral_id: blehub::PeripheralId,
    advertisement_data: &NSDictionary<NSString, AnyObject>,
    rssi: &NSNumber,
) -> blehub::AdvertisementObservation {
    let mut advertised_services = Vec::new();
    let service_keys = unsafe {
        [
            CBAdvertisementDataServiceUUIDsKey,
            CBAdvertisementDataOverflowServiceUUIDsKey,
        ]
    };
    for key in service_keys {
        let Some(value) = advertisement_data.objectForKey(key) else {
            continue;
        };
        let services: Retained<objc2_foundation::NSArray<CBUUID>> =
            unsafe { Retained::cast_unchecked(value) };
        for uuid in &*services {
            let mapped = canonical_uuid(&uuid);
            if !advertised_services.contains(&mapped) {
                advertised_services.push(mapped);
            }
        }
    }

    let local_name = advertisement_data
        .objectForKey(unsafe { CBAdvertisementDataLocalNameKey })
        .and_then(|value| value.downcast::<NSString>().ok())
        .map(|value| value.to_string());

    let manufacturer_data = advertisement_data
        .objectForKey(unsafe { CBAdvertisementDataManufacturerDataKey })
        .and_then(|value| value.downcast::<NSData>().ok())
        .and_then(|data| {
            let bytes = data.to_vec();
            if bytes.len() < 2 {
                return None;
            }
            Some(ManufacturerData {
                company_id: u16::from_le_bytes([bytes[0], bytes[1]]),
                payload: bytes[2..].to_vec(),
            })
        })
        .into_iter()
        .collect();

    let mut service_data: Vec<ServiceData> = advertisement_data
        .objectForKey(unsafe { CBAdvertisementDataServiceDataKey })
        .map(|value| unsafe { Retained::cast_unchecked::<NSDictionary<CBUUID, NSData>>(value) })
        .map(|dictionary| {
            let mut entries = Vec::new();
            for uuid in dictionary.keys() {
                let Some(payload) = dictionary.objectForKey(&uuid) else {
                    continue;
                };
                entries.push(ServiceData {
                    service_uuid: canonical_uuid(&uuid),
                    payload: payload.to_vec(),
                });
            }
            entries
        })
        .unwrap_or_default();
    service_data.sort_by(|left, right| left.service_uuid.value.cmp(&right.service_uuid.value));

    let connectable = advertisement_data
        .objectForKey(unsafe { CBAdvertisementDataIsConnectable })
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .map(|value| value.as_bool());

    blehub::AdvertisementObservation {
        scan_session_id,
        peripheral_id,
        local_name,
        advertised_services,
        manufacturer_data,
        service_data,
        rssi: Some(rssi.as_i16()),
        connectable,
    }
}

/// The bytes a CoreBluetooth descriptor value actually carries.
///
/// A characteristic value is `NSData`; the Client Characteristic Configuration descriptor is an
/// `NSNumber` (the 16-bit little-endian ATT value); a user-description descriptor is a string. An
/// unknown shape stays `None`, and the caller reports a failure rather than guessing.
pub(crate) fn descriptor_value_bytes(value: Option<&AnyObject>) -> Option<Vec<u8>> {
    let value = value?;
    let retained: Retained<AnyObject> =
        unsafe { Retained::retain(value as *const AnyObject as *mut AnyObject) }?;
    if let Ok(data) = retained.clone().downcast::<NSData>() {
        return Some(data.to_vec());
    }
    if let Ok(number) = retained.clone().downcast::<NSNumber>() {
        let raw = number.as_u16();
        return Some(vec![(raw & 0xff) as u8, (raw >> 8) as u8]);
    }
    if let Ok(text) = retained.downcast::<NSString>() {
        return Some(text.to_string().into_bytes());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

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
            AdapterState::Unknown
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
}
