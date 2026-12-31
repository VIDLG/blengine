//! GATT discovery, characteristic/descriptor I/O, and notification subscription commands.

use bleng_wire::{GattCharacteristic, GattService};

use crate::client::{self, CharacteristicTarget, ClientError, SubscriptionEvent};
use crate::{CliError, checked_deadline};

use super::args::{
    DescriptorAction, DescriptorArgs, DescriptorReadArgs, DescriptorWriteArgs, GattArgs, ReadArgs,
    SubscribeArgs, WriteArgs,
};
use super::{CLIENT_TIMEOUT, operation_timeout, with_peer};

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_of(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then(|| text.to_owned())
}

fn print_bytes(bytes: &[u8]) {
    match text_of(bytes) {
        Some(text) => println!("value: {text:?} ({})", hex_bytes(bytes)),
        None => println!("value: {}", hex_bytes(bytes)),
    }
}

fn properties_text(properties: &bleng_wire::CharacteristicProperties) -> String {
    let mut parts = Vec::new();
    if properties.readable {
        parts.push("read");
    }
    if properties.writable_with_response {
        parts.push("write");
    }
    if properties.writable_without_response {
        parts.push("write-without-response");
    }
    if properties.notifiable {
        parts.push("notify");
    }
    if properties.indicatable {
        parts.push("indicate");
    }
    parts.join(" ")
}

fn print_gatt(view: &client::GattView) {
    println!("gatt session: {}", view.session);
    for service in &view.services {
        let kind = if !service.primary {
            "secondary"
        } else {
            "primary"
        };
        println!("service {} ({kind}, id {})", service.uuid, service.id);
        for characteristic in &service.characteristics {
            println!(
                "  characteristic {} (id {}) [{}]",
                characteristic.uuid,
                characteristic.id,
                properties_text(&characteristic.properties)
            );
            for descriptor in &characteristic.descriptors {
                println!("    descriptor {} (id {})", descriptor.uuid, descriptor.id);
            }
        }
    }
}

fn resolve<'a>(
    services: &'a [GattService],
    uuid: &str,
    service: Option<&str>,
) -> Result<(String, &'a GattCharacteristic), CliError> {
    client::find_characteristic(services, uuid, service)
        .map_err(|message| CliError::Usage(message.to_owned()))
}

fn parse_value(args: &WriteArgs) -> Result<Vec<u8>, CliError> {
    parse_bytes(&args.value, args.hex)
}

/// UTF-8 text unless `hex`, in which case spaces/colons/dashes are ignored between bytes.
fn parse_bytes(value: &str, hex: bool) -> Result<Vec<u8>, CliError> {
    let bytes =
        if !hex {
            value.as_bytes().to_vec()
        } else {
            let digits: String = value
                .chars()
                .filter(|character| !matches!(character, ' ' | ':' | '-'))
                .collect();
            if !digits.len().is_multiple_of(2)
                || !digits
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())
            {
                return Err(CliError::Usage(format!(
                    "--hex value must be an even number of hex digits, got {value:?}"
                )));
            }
            let mut decoded = Vec::with_capacity(digits.len() / 2);
            for pair in digits.as_bytes().chunks(2) {
                let text = std::str::from_utf8(pair).unwrap_or_default();
                decoded.push(u8::from_str_radix(text, 16).map_err(|error| {
                    CliError::Usage(format!("invalid hex byte {text:?}: {error}"))
                })?);
            }
            decoded
        };
    if bytes.len() > bleng_core::MAX_WRITE_VALUE_BYTES {
        return Err(CliError::Usage(format!(
            "write payload is {} bytes, exceeding maximum of {} bytes",
            bytes.len(),
            bleng_core::MAX_WRITE_VALUE_BYTES
        )));
    }
    Ok(bytes)
}

pub(super) async fn cmd_gatt(args: GattArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "services": view.services,
                })
            );
        } else {
            print_gatt(&view);
        }
        Ok(())
    })
}

fn validate_uuid_selector(field: &str, value: &str) -> Result<(), CliError> {
    let valid = bleng_core::BluetoothUuid::canonicalize(value).is_some()
        || (value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if !valid {
        return Err(CliError::Usage(format!(
            "`{field}` `{value}` is not a valid Bluetooth UUID"
        )));
    }
    Ok(())
}

pub(super) async fn cmd_read(args: ReadArgs) -> Result<(), CliError> {
    validate_uuid_selector("characteristic", &args.characteristic)?;
    if let Some(service) = args.service.as_deref() {
        validate_uuid_selector("--service", service)?;
    }
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let value = client::read_characteristic(
            &mut session,
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "value": bleng_wire::base64_encode(&value),
                    "hex": hex_bytes(&value),
                    "text": text_of(&value),
                })
            );
        } else {
            println!("characteristic: {}", args.characteristic);
            print_bytes(&value);
        }
        Ok(())
    })
}

pub(super) async fn cmd_write(args: WriteArgs) -> Result<(), CliError> {
    validate_uuid_selector("characteristic", &args.characteristic)?;
    if let Some(service) = args.service.as_deref() {
        validate_uuid_selector("--service", service)?;
    }
    let value = parse_value(&args)?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        client::write_characteristic(
            &mut session,
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            &value,
            args.write_type.into(),
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "written": true,
                    "hex": hex_bytes(&value),
                })
            );
        } else {
            println!("written {} ({} bytes)", args.characteristic, value.len());
        }
        Ok(())
    })
}

pub(super) async fn cmd_subscribe(args: SubscribeArgs) -> Result<(), CliError> {
    validate_uuid_selector("characteristic", &args.characteristic)?;
    if let Some(service) = args.service.as_deref() {
        validate_uuid_selector("--service", service)?;
    }
    let _ = checked_deadline(args.timeout, "--timeout")?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let subscription = client::subscribe(
            &mut session,
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            args.mode.into(),
            operation_timeout(),
        )
        .await?;
        if !args.client.json {
            println!("subscribed: {subscription}");
        }
        let deadline = checked_deadline(args.timeout, "--timeout")?;
        let mut seen = 0_u32;
        loop {
            if args.count.is_some_and(|count| seen >= count) {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match client::next_subscription_event(&mut session, remaining).await {
                Ok(SubscriptionEvent::Notification {
                    characteristic,
                    value,
                }) => {
                    seen += 1;
                    if args.client.json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "type": "notification",
                                "characteristic": characteristic,
                                "value": bleng_wire::base64_encode(&value),
                                "hex": hex_bytes(&value),
                                "text": text_of(&value),
                            })
                        );
                    } else {
                        print!("[{characteristic}] ");
                        print_bytes(&value);
                    }
                }
                Ok(SubscriptionEvent::Ended { reason }) => {
                    if args.client.json {
                        println!("{}", serde_json::json!({"type": "ended", "reason": reason}));
                    } else {
                        println!("subscription ended: {reason}");
                    }
                    break;
                }
                Err(ClientError::Timeout) => break,
                Err(error) => return Err(error.into()),
            }
        }
        let _ = client::unsubscribe(
            &mut session,
            &connection,
            &view.session,
            &subscription,
            operation_timeout(),
        )
        .await;
        Ok(())
    })
}

pub(super) async fn cmd_descriptor(args: DescriptorArgs) -> Result<(), CliError> {
    match args.action {
        DescriptorAction::Read(args) => descriptor_read(args).await,
        DescriptorAction::Write(args) => descriptor_write(args).await,
    }
}

async fn descriptor_read(args: DescriptorReadArgs) -> Result<(), CliError> {
    validate_uuid_selector("characteristic", &args.characteristic)?;
    if let Some(service) = args.service.as_deref() {
        validate_uuid_selector("--service", service)?;
    }
    validate_uuid_selector("descriptor", &args.descriptor)?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, row) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let descriptor = client::find_descriptor(row, &args.descriptor).map_err(CliError::Usage)?;
        let value = client::read_descriptor(
            &mut session,
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            &descriptor,
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "descriptor": descriptor,
                    "value": bleng_wire::base64_encode(&value),
                    "hex": hex_bytes(&value),
                    "text": text_of(&value),
                })
            );
        } else {
            println!("descriptor: {}", args.descriptor);
            print_bytes(&value);
        }
        Ok(())
    })
}

async fn descriptor_write(args: DescriptorWriteArgs) -> Result<(), CliError> {
    validate_uuid_selector("characteristic", &args.characteristic)?;
    if let Some(service) = args.service.as_deref() {
        validate_uuid_selector("--service", service)?;
    }
    validate_uuid_selector("descriptor", &args.descriptor)?;
    let value = parse_bytes(&args.value, args.hex)?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, row) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let descriptor = client::find_descriptor(row, &args.descriptor).map_err(CliError::Usage)?;
        client::write_descriptor(
            &mut session,
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            &descriptor,
            &value,
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "descriptor": descriptor,
                    "hex": hex_bytes(&value),
                    "written": true,
                })
            );
        } else {
            println!(
                "wrote descriptor {} ({}): {}",
                args.descriptor,
                view.session,
                hex_bytes(&value)
            );
        }
        Ok(())
    })
}
