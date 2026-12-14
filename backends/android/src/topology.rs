//! Discovered Android GATT topology and attribute lookup.

use bleng_core::{
    BleErrorCategory, BleEventError, CharacteristicProperties, ConnectionId, GattCharacteristic,
    GattCharacteristicId, GattDatabase, GattDescriptor, GattDescriptorId, GattService,
    GattServiceId, GattSessionId,
};

use crate::mapper::{properties, uuid};

/// How the framework addresses one descriptor: its owning characteristic's instance id plus the
/// descriptor's index inside it (Android exposes no descriptor instance id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DescriptorTarget {
    pub(crate) characteristic_instance: i32,
    pub(crate) descriptor_index: i32,
}

/// What one discovery found, with the ids this backend allocated for it.
pub(crate) struct Topology {
    pub(crate) services: Vec<ServiceNode>,
}

pub(crate) struct ServiceNode {
    pub(crate) id: GattServiceId,
    pub(crate) uuid: String,
    pub(crate) primary: bool,
    pub(crate) characteristics: Vec<CharacteristicNode>,
}

pub(crate) struct CharacteristicNode {
    pub(crate) id: GattCharacteristicId,
    pub(crate) uuid: String,
    pub(crate) properties: CharacteristicProperties,
    /// The framework's own identity for this attribute, used for reads and writes.
    pub(crate) instance: i32,
    pub(crate) descriptors: Vec<DescriptorNode>,
}

pub(crate) struct DescriptorNode {
    pub(crate) id: GattDescriptorId,
    pub(crate) uuid: String,
}

impl Topology {
    pub(crate) fn characteristic(&self, id: GattCharacteristicId) -> Option<&CharacteristicNode> {
        self.services
            .iter()
            .flat_map(|service| service.characteristics.iter())
            .find(|characteristic| characteristic.id == id)
    }

    /// One descriptor with the addressing the framework needs: its characteristic's instance id and
    /// its own index inside that characteristic.
    pub(crate) fn descriptor(
        &self,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
    ) -> Option<(i32, i32, &DescriptorNode)> {
        let node = self.characteristic(characteristic)?;
        let index = node
            .descriptors
            .iter()
            .position(|value| value.id == descriptor)?;
        let descriptor_index = i32::try_from(index).ok()?;
        Some((node.instance, descriptor_index, &node.descriptors[index]))
    }

    /// The canonical snapshot of this discovery.
    pub(crate) fn database(
        &self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
    ) -> GattDatabase {
        GattDatabase {
            connection_id,
            gatt_session_id,
            services: self
                .services
                .iter()
                .map(|service| GattService {
                    id: service.id,
                    uuid: uuid(&service.uuid),
                    primary: service.primary,
                    characteristics: service
                        .characteristics
                        .iter()
                        .map(|characteristic| GattCharacteristic {
                            id: characteristic.id,
                            uuid: uuid(&characteristic.uuid),
                            properties: characteristic.properties,
                            descriptors: characteristic
                                .descriptors
                                .iter()
                                .map(|descriptor| GattDescriptor {
                                    id: descriptor.id,
                                    uuid: uuid(&descriptor.uuid),
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

fn exhausted_ids() -> BleEventError {
    bleng_backend_kit::event_error(
        BleErrorCategory::Internal,
        "the Android attribute id space is exhausted",
    )
}

/// Allocates canonical ids for the table carried by the discovery callback.
pub(crate) fn discover_topology(
    state: &mut crate::model::State,
    connection: u64,
    session: GattSessionId,
    blob: &[u8],
) -> Result<(Topology, GattDatabase), BleEventError> {
    let raw = crate::mapper::topology(blob).ok_or_else(|| {
        bleng_backend_kit::event_error(
            BleErrorCategory::Internal,
            "the seam's topology blob is truncated",
        )
    })?;
    // Android callbacks identify a characteristic by instance alone, even across services.
    let mut instances = std::collections::HashSet::new();
    for node in raw.iter().flat_map(|service| &service.characteristics) {
        if !instances.insert(node.instance) {
            return Err(bleng_backend_kit::event_error(
                BleErrorCategory::Internal,
                "Android discovery returned a duplicate characteristic instance",
            ));
        }
    }
    let mut topology = Topology {
        services: Vec::new(),
    };
    for service in &raw {
        let mut characteristics = Vec::new();
        for characteristic in &service.characteristics {
            let descriptors = characteristic
                .descriptors
                .iter()
                .map(|descriptor_uuid| {
                    Ok(DescriptorNode {
                        id: state.descriptor_id().ok_or_else(exhausted_ids)?,
                        uuid: descriptor_uuid.clone(),
                    })
                })
                .collect::<Result<Vec<_>, BleEventError>>()?;
            characteristics.push(CharacteristicNode {
                id: state.characteristic_id().ok_or_else(exhausted_ids)?,
                uuid: characteristic.uuid.clone(),
                properties: properties(i32::from(characteristic.properties)),
                instance: characteristic.instance,
                descriptors,
            });
        }
        topology.services.push(ServiceNode {
            id: state.service_id().ok_or_else(exhausted_ids)?,
            uuid: service.uuid.clone(),
            primary: service.primary,
            characteristics,
        });
    }
    let database = topology.database(ConnectionId { value: connection }, session);
    Ok((topology, database))
}
