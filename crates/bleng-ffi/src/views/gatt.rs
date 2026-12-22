//! `GattSessionId`-scoped service discovery with flat value trees and characteristic/descriptor I/O.

use std::sync::Arc;

use bleng::lanes::{GattHandoff, GattSessionValidity};
use bleng::{
    DiscoverGattOperation, ReadDescriptorOperation, ReadOperation, WriteDescriptorOperation,
    WriteOperation,
};
use bleng_core::{
    BluetoothUuid, CancelOutcome, CharacteristicProperties, GattCharacteristicId, GattDatabase,
    GattDescriptorId, WriteType,
};

use crate::failure::{BlengFfiError, bleng_failure, cancel_op, validate_timeout, wait_value};
use crate::views::connection::CentralConnection;
use crate::views::{ConnectionBinding, GattBinding};

/// Plain value descriptor returned inside [`ForeignGattCharacteristic::descriptors`].
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignGattDescriptor {
    pub id: u64,
    pub uuid: BluetoothUuid,
}

/// Plain value characteristic returned inside [`ForeignGattService::characteristics`].
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignGattCharacteristic {
    pub id: u64,
    pub uuid: BluetoothUuid,
    pub properties: CharacteristicProperties,
    pub descriptors: Vec<ForeignGattDescriptor>,
}

/// Plain value service returned in one shot by [`CentralGattSession::services`].
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignGattService {
    pub id: u64,
    pub uuid: BluetoothUuid,
    pub primary: bool,
    pub characteristics: Vec<ForeignGattCharacteristic>,
}

#[derive(uniffi::Object)]
pub struct CentralGattDiscovery {
    binding: ConnectionBinding,
    handoff: GattHandoff,
}

/// Owner- and session-scoped GATT capability holding the discovered flat attribute tree.
#[derive(uniffi::Object)]
pub struct CentralGattSession {
    binding: GattBinding,
    operation: Arc<DiscoverGattOperation>,
    validity: GattSessionValidity,
    services: Vec<ForeignGattService>,
}

impl CentralGattSession {
    pub(crate) fn binding(&self) -> &GattBinding {
        &self.binding
    }

    fn from_database(
        binding: ConnectionBinding,
        operation: Arc<DiscoverGattOperation>,
        database: GattDatabase,
        validity: GattSessionValidity,
    ) -> Arc<Self> {
        let gatt = GattBinding {
            connection: binding,
            session: database.gatt_session_id,
        };
        let services = database
            .services
            .into_iter()
            .map(|service| ForeignGattService {
                id: service.id.value,
                uuid: service.uuid,
                primary: service.primary,
                characteristics: service
                    .characteristics
                    .into_iter()
                    .map(|characteristic| ForeignGattCharacteristic {
                        id: characteristic.id.value,
                        uuid: characteristic.uuid,
                        properties: characteristic.properties,
                        descriptors: characteristic
                            .descriptors
                            .into_iter()
                            .map(|descriptor| ForeignGattDescriptor {
                                id: descriptor.id.value,
                                uuid: descriptor.uuid,
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        Arc::new(Self {
            binding: gatt,
            operation,
            validity,
            services,
        })
    }
}

#[derive(uniffi::Object)]
pub struct CentralRead {
    operation: Arc<ReadOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralWrite {
    operation: Arc<WriteOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralDescriptorRead {
    operation: Arc<ReadDescriptorOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralDescriptorWrite {
    operation: Arc<WriteDescriptorOperation>,
}

#[uniffi::export]
impl CentralConnection {
    pub fn begin_discover_gatt(&self) -> Result<Arc<CentralGattDiscovery>, BlengFfiError> {
        let binding = self.connection_binding();
        let handoff = binding.submit(|bleng, conn| bleng.begin_discover_gatt_lane(conn))?;
        Ok(Arc::new(CentralGattDiscovery { binding, handoff }))
    }
}

#[uniffi::export]
impl CentralGattDiscovery {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Arc<CentralGattSession>, BlengFfiError> {
        let database = wait_value(&self.handoff.operation, timeout_ms).await?;
        Ok(CentralGattSession::from_database(
            self.binding.clone(),
            Arc::clone(&self.handoff.operation),
            database,
            self.handoff.validity.clone(),
        ))
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.handoff.operation).await
    }
}

#[uniffi::export]
impl CentralGattSession {
    /// Waits for this particular database to retire. A timeout leaves the observation reusable.
    pub async fn await_invalidated(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let validity = self.validity.clone();
        if validity.is_invalidated() {
            return Ok(());
        }
        // Observe through the operation's `RuntimeOwner` timer so invalidation settles cleanly
        // even across `Central::shutdown()` without pinning `Arc<Bleng>`.
        self.operation
            .observe_with_timeout(timeout_ms, async move {
                validity.invalidated().await;
            })
            .await
            .map_err(|error| {
                BlengFfiError::from(bleng_failure(bleng_core::FailureDomain::Observation, error))
            })
    }
    pub fn same_session(&self, other: Arc<Self>) -> bool {
        self.binding.connection.owner_id == other.binding.connection.owner_id
            && self.binding.connection.connection == other.binding.connection.connection
            && self.binding.session == other.binding.session
    }

    /// Returns the entire discovered GATT tree in one FFI crossing.
    pub fn services(&self) -> Vec<ForeignGattService> {
        self.services.clone()
    }

    pub fn begin_read_characteristic(
        &self,
        characteristic_id: u64,
    ) -> Result<Arc<CentralRead>, BlengFfiError> {
        let operation = self.binding.submit(|bleng, conn, session| {
            bleng.begin_read_characteristic(
                conn,
                session,
                GattCharacteristicId {
                    value: characteristic_id,
                },
            )
        })?;
        Ok(Arc::new(CentralRead { operation }))
    }

    pub fn begin_write_characteristic(
        &self,
        characteristic_id: u64,
        value: Vec<u8>,
        write_type: WriteType,
    ) -> Result<Arc<CentralWrite>, BlengFfiError> {
        let operation = self.binding.submit(|bleng, conn, session| {
            bleng.begin_write_characteristic(
                conn,
                session,
                GattCharacteristicId {
                    value: characteristic_id,
                },
                value,
                write_type,
            )
        })?;
        Ok(Arc::new(CentralWrite { operation }))
    }

    pub fn begin_read_descriptor(
        &self,
        characteristic_id: u64,
        descriptor_id: u64,
    ) -> Result<Arc<CentralDescriptorRead>, BlengFfiError> {
        let operation = self.binding.submit(|bleng, conn, session| {
            bleng.begin_read_descriptor(
                conn,
                session,
                GattCharacteristicId {
                    value: characteristic_id,
                },
                GattDescriptorId {
                    value: descriptor_id,
                },
            )
        })?;
        Ok(Arc::new(CentralDescriptorRead { operation }))
    }

    pub fn begin_write_descriptor(
        &self,
        characteristic_id: u64,
        descriptor_id: u64,
        value: Vec<u8>,
    ) -> Result<Arc<CentralDescriptorWrite>, BlengFfiError> {
        let operation = self.binding.submit(|bleng, conn, session| {
            bleng.begin_write_descriptor(
                conn,
                session,
                GattCharacteristicId {
                    value: characteristic_id,
                },
                GattDescriptorId {
                    value: descriptor_id,
                },
                value,
            )
        })?;
        Ok(Arc::new(CentralDescriptorWrite { operation }))
    }
}

#[uniffi::export]
impl CentralRead {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Vec<u8>, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralWrite {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralDescriptorRead {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Vec<u8>, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralDescriptorWrite {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}
