//! Step-by-step CoreBluetooth GATT discovery state machine.

use bleng_core::{
    BleEvent, ConnectionId, GattCharacteristic, GattDatabase, GattDescriptor, GattService,
};
use objc2_core_bluetooth::{CBCharacteristic, CBPeripheral, CBService};
use objc2_foundation::NSError;

use crate::mapper;
use crate::model::{
    CharacteristicDraft, Connection, DescriptorDraft, DescriptorEntry, Discovery, DiscoveryStage,
    MAXIMUM_DISCOVERED_CHARACTERISTICS, MAXIMUM_DISCOVERED_DESCRIPTORS,
    MAXIMUM_DISCOVERED_SERVICES, OrphanDiscovery, ServiceDraft, State,
};
use crate::native::NativeRetained;
use crate::shared::command_completed;

#[derive(Clone, Copy)]
pub(crate) enum DiscoveryReply<'a> {
    Services,
    Characteristics(&'a CBService),
    Descriptors(&'a CBCharacteristic),
}

pub(crate) fn handle_native_reply(
    state: &mut State,
    connection_id: ConnectionId,
    peripheral: &CBPeripheral,
    reply: DiscoveryReply<'_>,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    // The services callback has no attribute identity. Never release a replacement peer's lane.
    let current = state
        .connection(connection_id)
        .and_then(|link| state.peripheral(link.peripheral_id));
    if !current.is_some_and(|native| std::ptr::eq(native.as_ref(), peripheral)) {
        return;
    }
    handle_discovery_reply(
        state,
        connection_id,
        reply,
        error,
        events,
        |mut draft, state, events| {
            match reply {
                DiscoveryReply::Services => collect_services(&mut draft, state, peripheral)?,
                DiscoveryReply::Characteristics(service) => {
                    collect_characteristics(&mut draft, state, service)?;
                }
                DiscoveryReply::Descriptors(characteristic) => {
                    collect_descriptors(&mut draft, state, characteristic)?;
                }
            }
            if matches!(draft.stage, DiscoveryStage::Complete) {
                finish_discovery(draft, state, events);
            } else {
                drive_discovery(draft, state, peripheral);
            }
            Ok(())
        },
    );
}

/// A matched reply either consumes an orphan, retires the command, or advances the draft.
/// Always recheck the lane after the step, including early returns on local validation errors.
pub(crate) fn handle_discovery_reply(
    state: &mut State,
    connection_id: ConnectionId,
    reply: DiscoveryReply<'_>,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
    advance: impl FnOnce(Discovery, &mut State, &mut Vec<BleEvent>) -> Result<(), &'static str>,
) {
    let timers = state.timers.clone();
    let Some(link) = state.connected_connection_mut(connection_id) else {
        return;
    };
    if let Some(orphan) = link.orphans.discovery() {
        let matches = match (orphan, reply) {
            (OrphanDiscovery::Services, DiscoveryReply::Services) => true,
            (
                OrphanDiscovery::Characteristics(expected),
                DiscoveryReply::Characteristics(service),
            ) => std::ptr::eq(expected.as_ref(), service),
            (
                OrphanDiscovery::Descriptors(expected),
                DiscoveryReply::Descriptors(characteristic),
            ) => std::ptr::eq(expected.as_ref(), characteristic),
            _ => false,
        };
        if !matches {
            return;
        }
        link.clear_orphan_discovery(timers.as_ref());
    } else {
        let Some(stage) = link.discovery.as_ref().map(|draft| draft.stage) else {
            return;
        };
        let context = match reply {
            DiscoveryReply::Services => "CoreBluetooth service discovery failed",
            DiscoveryReply::Characteristics(_) => "CoreBluetooth characteristic discovery failed",
            DiscoveryReply::Descriptors(_) => "CoreBluetooth descriptor discovery failed",
        };
        let matches = |draft: &Discovery| match (stage, reply) {
            (DiscoveryStage::Services, DiscoveryReply::Services) => true,
            (
                DiscoveryStage::Characteristics { service },
                DiscoveryReply::Characteristics(native),
            ) => draft
                .services
                .get(service)
                .is_some_and(|entry| std::ptr::eq(entry.native.as_ref(), native)),
            (
                DiscoveryStage::Descriptors {
                    service,
                    characteristic,
                },
                DiscoveryReply::Descriptors(native),
            ) => draft
                .services
                .get(service)
                .and_then(|entry| entry.characteristics.get(characteristic))
                .is_some_and(|entry| std::ptr::eq(entry.native.as_ref(), native)),
            _ => false,
        };
        if let Some(draft) =
            take_discovery_for(link, timers.as_ref(), matches, error, context, events)
        {
            let command = draft.command;
            if let Err(detail) = advance(draft, state, events) {
                state.cancel_watchdog(connection_id);
                events.push(command_completed(
                    command,
                    Some(mapper::internal_error(detail)),
                ));
            }
        }
    }
    crate::gatt::drive_io(state, connection_id, events);
}

fn collect_services(
    discovery: &mut Discovery,
    state: &mut State,
    peripheral: &CBPeripheral,
) -> Result<(), &'static str> {
    let services = unsafe { peripheral.services() };
    let service_count = services.as_ref().map_or(0, |list| list.len());
    if service_count > MAXIMUM_DISCOVERED_SERVICES {
        return Err("CoreBluetooth returned more services than this backend accepts");
    }
    if let Some(services) = services {
        for service in &*services {
            let value = state
                .allocate_attribute_id()
                .ok_or("Apple attribute id space is exhausted")?;
            let native_uuid = unsafe { service.UUID() };
            let uuid = mapper::canonical_uuid(&native_uuid);
            let primary = unsafe { service.isPrimary() };
            discovery.services.push(ServiceDraft {
                id: bleng_core::GattServiceId { value },
                uuid,
                primary,
                native: NativeRetained(service),
                characteristics: Vec::new(),
            });
        }
    }
    discovery.stage = if discovery.services.is_empty() {
        DiscoveryStage::Complete
    } else {
        DiscoveryStage::Characteristics { service: 0 }
    };
    Ok(())
}

fn collect_characteristics(
    discovery: &mut Discovery,
    state: &mut State,
    service: &CBService,
) -> Result<(), &'static str> {
    let DiscoveryStage::Characteristics { service: index } = discovery.stage else {
        return Err("unexpected characteristic discovery stage");
    };
    let characteristics = unsafe { service.characteristics() };
    let characteristic_len = characteristics.as_ref().map_or(0, |list| list.len());
    let total = discovery.characteristic_count + characteristic_len;
    if total > MAXIMUM_DISCOVERED_CHARACTERISTICS {
        return Err("CoreBluetooth returned more characteristics than this backend accepts");
    }
    discovery.characteristic_count = total;
    let mut drafts = Vec::with_capacity(characteristic_len);
    if let Some(characteristics) = characteristics {
        for characteristic in &*characteristics {
            let value = state
                .allocate_attribute_id()
                .ok_or("Apple attribute id space is exhausted")?;
            let native_uuid = unsafe { characteristic.UUID() };
            let uuid = mapper::canonical_uuid(&native_uuid);
            let properties = mapper::properties(unsafe { characteristic.properties() });
            drafts.push(CharacteristicDraft {
                id: bleng_core::GattCharacteristicId { value },
                uuid,
                properties,
                native: NativeRetained(characteristic),
                descriptors: Vec::new(),
            });
        }
    }
    let empty = drafts.is_empty();
    if let Some(service) = discovery.services.get_mut(index) {
        service.characteristics = drafts;
    }
    if empty {
        advance_after_characteristics(discovery, index);
    } else {
        discovery.stage = DiscoveryStage::Descriptors {
            service: index,
            characteristic: 0,
        };
    }
    Ok(())
}

fn collect_descriptors(
    discovery: &mut Discovery,
    state: &mut State,
    characteristic: &CBCharacteristic,
) -> Result<(), &'static str> {
    let DiscoveryStage::Descriptors {
        service: service_index,
        characteristic: characteristic_index,
    } = discovery.stage
    else {
        return Err("unexpected descriptor discovery stage");
    };
    let descriptors = unsafe { characteristic.descriptors() };
    let descriptor_len = descriptors.as_ref().map_or(0, |list| list.len());
    let total = discovery.descriptor_count + descriptor_len;
    if total > MAXIMUM_DISCOVERED_DESCRIPTORS {
        return Err("CoreBluetooth returned more descriptors than this backend accepts");
    }
    discovery.descriptor_count = total;
    let mut drafts = Vec::with_capacity(descriptor_len);
    if let Some(descriptors) = descriptors {
        for descriptor in &*descriptors {
            let value = state
                .allocate_attribute_id()
                .ok_or("Apple attribute id space is exhausted")?;
            let native_uuid = unsafe { descriptor.UUID() };
            let uuid = mapper::canonical_uuid(&native_uuid);
            drafts.push(DescriptorDraft {
                id: bleng_core::GattDescriptorId { value },
                uuid,
                native: NativeRetained(descriptor),
            });
        }
    }
    if let Some(service) = discovery.services.get_mut(service_index)
        && let Some(characteristic) = service.characteristics.get_mut(characteristic_index)
    {
        characteristic.descriptors = drafts;
    }
    let next_characteristic = characteristic_index + 1;
    let has_more = discovery
        .services
        .get(service_index)
        .is_some_and(|service| service.characteristics.len() > next_characteristic);
    if has_more {
        discovery.stage = DiscoveryStage::Descriptors {
            service: service_index,
            characteristic: next_characteristic,
        };
    } else {
        advance_after_characteristics(discovery, service_index);
    }
    Ok(())
}

pub(crate) fn take_discovery_for(
    link: &mut Connection,
    timers: Option<&bleng_backend_kit::timer::TimerHandle>,
    matches: impl FnOnce(&Discovery) -> bool,
    error: Option<&NSError>,
    context: &str,
    events: &mut Vec<BleEvent>,
) -> Option<Discovery> {
    if !link.discovery.as_ref().is_some_and(matches) {
        return None;
    }
    if let Some(error) = error {
        link.retire_discovery(timers, &mapper::gatt_error(Some(error), context), events);
        return None;
    }
    link.discovery.take()
}

fn drive_discovery(discovery: Discovery, state: &mut State, peripheral: &CBPeripheral) {
    let connection_id = discovery.connection;
    let Some(link) = state.connection_mut(connection_id) else {
        return;
    };
    let discovery = link.discovery.insert(discovery);
    let mut advanced = false;
    match discovery.stage {
        DiscoveryStage::Services | DiscoveryStage::Complete => {}
        DiscoveryStage::Characteristics { service } => {
            if let Some(draft) = discovery.services.get(service) {
                unsafe {
                    peripheral.discoverCharacteristics_forService(None, draft.native.as_ref())
                };
                advanced = true;
            }
        }
        DiscoveryStage::Descriptors {
            service,
            characteristic,
        } => {
            if let Some(draft) = discovery
                .services
                .get(service)
                .and_then(|service| service.characteristics.get(characteristic))
            {
                unsafe { peripheral.discoverDescriptorsForCharacteristic(draft.native.as_ref()) };
                advanced = true;
            }
        }
    }
    if advanced {
        // Refresh the discovery watchdog on each forward step so large GATT tables making steady
        // progress do not falsely time out under a single fixed budget.
        state.arm_watchdog(connection_id, crate::model::WatchdogKind::Discovery);
    }
}

/// Moves the stage to the next service, or to `Complete` once all services have been walked.
pub(crate) fn advance_after_characteristics(discovery: &mut Discovery, completed_service: usize) {
    let next = completed_service + 1;
    if discovery.services.len() > next {
        discovery.stage = DiscoveryStage::Characteristics { service: next };
    } else {
        discovery.stage = DiscoveryStage::Complete;
    }
}

pub(crate) fn finish_discovery(
    discovery: Discovery,
    state: &mut State,
    events: &mut Vec<BleEvent>,
) {
    state.cancel_watchdog(discovery.connection);
    let Some(connection) = state.connection_mut(discovery.connection) else {
        return;
    };
    connection.gatt_session = Some(discovery.gatt_session);
    connection.clear_database();
    let mut services = Vec::with_capacity(discovery.services.len());
    for service in discovery.services {
        let ServiceDraft {
            id,
            native: _service_native,
            uuid,
            primary,
            characteristics: drafts,
        } = service;
        let mut characteristics = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let CharacteristicDraft {
                id,
                native,
                uuid,
                properties,
                descriptors: descriptor_drafts,
            } = draft;
            let mut descriptors = Vec::with_capacity(descriptor_drafts.len());
            for descriptor in descriptor_drafts {
                descriptors.push(GattDescriptor {
                    id: descriptor.id,
                    uuid: descriptor.uuid.clone(),
                });
                connection.descriptors.insert(
                    descriptor.id,
                    DescriptorEntry {
                        characteristic: id,
                        uuid: descriptor.uuid,
                        native: descriptor.native,
                    },
                );
            }
            characteristics.push(GattCharacteristic {
                id,
                uuid,
                properties,
                descriptors,
            });
            connection.characteristics.insert(id, native);
        }
        services.push(GattService {
            id,
            uuid,
            primary,
            characteristics,
        });
    }
    events.push(BleEvent::GattDiscovered {
        command_id: discovery.command,
        database: GattDatabase {
            connection_id: discovery.connection,
            gatt_session_id: discovery.gatt_session,
            services,
        },
    });
    events.push(command_completed(discovery.command, None));
}

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod discovery_tests;
