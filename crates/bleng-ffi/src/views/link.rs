//! Connection-level non-GATT operations on [`CentralConnection`]: RSSI, MTU, PHY, link priority,
//! bonding, and GATT cache refresh.

use std::sync::Arc;

use bleng::failure::{bond_progress_end_failure, bond_progress_failure};
use bleng::lanes::{BondProgressDelivery, BondProgressStep};
use bleng::{
    BondOperation, MtuOperation, PhyOperation, ReadRssiOperation, RefreshGattCacheOperation,
    SetConnectionPriorityOperation,
};
use bleng_core::{
    BondState, CancelOutcome, ConnectionPriority, FailureDomain, MAX_MTU, MIN_MTU, MtuInfo,
    OperationFailure, PhyInfo, PhyPreference,
};

use crate::failure::{
    BlengFfiError, ble_failure, bleng_failure, cancel_op, validate_timeout, wait_value,
};
use crate::views::connection::CentralConnection;

/// One progress step on a bond lane: either a state report or lane end.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignBondProgress {
    State { state: BondState, ended: bool },
    Ended,
}

#[derive(uniffi::Object)]
pub struct CentralRssi {
    operation: Arc<ReadRssiOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralMtu {
    operation: Arc<MtuOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralPhy {
    operation: Arc<PhyOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralConnectionPriority {
    operation: Arc<SetConnectionPriorityOperation>,
}

#[derive(uniffi::Object)]
pub struct CentralBond {
    operation: Arc<BondOperation>,
    progress: Arc<BondProgressDelivery>,
}

/// One bounded GATT-cache refresh receipt.
#[derive(uniffi::Object)]
pub struct CentralRefreshGattCache {
    operation: Arc<RefreshGattCacheOperation>,
}

#[uniffi::export]
impl CentralConnection {
    pub fn begin_read_rssi(&self) -> Result<Arc<CentralRssi>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_read_rssi(conn))?;
        Ok(Arc::new(CentralRssi { operation }))
    }

    pub fn begin_request_mtu(&self, mtu: u16) -> Result<Arc<CentralMtu>, BlengFfiError> {
        if !(MIN_MTU..=MAX_MTU).contains(&mtu) {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_mtu",
                "mtu must be an integer between 23 and 517",
            )));
        }
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_request_mtu(conn, mtu))?;
        Ok(Arc::new(CentralMtu { operation }))
    }

    pub fn begin_query_mtu(&self) -> Result<Arc<CentralMtu>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_query_mtu(conn))?;
        Ok(Arc::new(CentralMtu { operation }))
    }

    pub fn begin_query_phy(&self) -> Result<Arc<CentralPhy>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_query_phy(conn))?;
        Ok(Arc::new(CentralPhy { operation }))
    }

    pub fn begin_request_phy(
        &self,
        preference: PhyPreference,
    ) -> Result<Arc<CentralPhy>, BlengFfiError> {
        if preference.tx.is_empty() {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_phy",
                "tx phy mask must enable at least one PHY",
            )));
        }
        if preference.rx.is_empty() {
            return Err(BlengFfiError::from(OperationFailure::input(
                "invalid_phy",
                "rx phy mask must enable at least one PHY",
            )));
        }
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_request_phy(conn, preference))?;
        Ok(Arc::new(CentralPhy { operation }))
    }

    pub fn begin_set_connection_priority(
        &self,
        priority: ConnectionPriority,
    ) -> Result<Arc<CentralConnectionPriority>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_set_connection_priority(conn, priority))?;
        Ok(Arc::new(CentralConnectionPriority { operation }))
    }

    pub fn begin_create_bond(
        &self,
        pin: Option<String>,
    ) -> Result<Arc<CentralBond>, BlengFfiError> {
        let handoff = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_create_bond_lane(conn, pin))?;
        Ok(Arc::new(CentralBond {
            operation: handoff.operation,
            progress: handoff.lane,
        }))
    }

    pub fn begin_remove_bond(&self) -> Result<Arc<CentralBond>, BlengFfiError> {
        let handoff = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_remove_bond_lane(conn))?;
        Ok(Arc::new(CentralBond {
            operation: handoff.operation,
            progress: handoff.lane,
        }))
    }

    pub fn begin_refresh_gatt_cache(&self) -> Result<Arc<CentralRefreshGattCache>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, conn| bleng.begin_refresh_gatt_cache(conn))?;
        Ok(Arc::new(CentralRefreshGattCache { operation }))
    }
}

#[uniffi::export]
impl CentralRssi {
    pub async fn wait(&self, timeout_ms: u32) -> Result<i16, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralMtu {
    pub async fn wait(&self, timeout_ms: u32) -> Result<MtuInfo, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralPhy {
    pub async fn wait(&self, timeout_ms: u32) -> Result<PhyInfo, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralConnectionPriority {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralBond {
    pub async fn wait(&self, timeout_ms: u32) -> Result<BondState, BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }

    pub async fn next_state(&self, timeout_ms: u32) -> Result<ForeignBondProgress, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let progress = Arc::clone(&self.progress);
        match self
            .operation
            .observe_with_timeout(timeout_ms, async move { progress.next_state().await })
            .await
        {
            Ok(Ok(BondProgressStep::State { state, ended })) => {
                Ok(ForeignBondProgress::State { state, ended })
            }
            Ok(Ok(BondProgressStep::End(end))) => match bond_progress_end_failure(end) {
                Some(failure) => Err(BlengFfiError::from(failure)),
                None => Ok(ForeignBondProgress::Ended),
            },
            Ok(Ok(BondProgressStep::Failed(error))) => Err(BlengFfiError::from(ble_failure(
                FailureDomain::Operation,
                "ble",
                error,
            ))),
            Ok(Err(error)) => Err(BlengFfiError::from(bond_progress_failure(error))),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
    }
}

#[uniffi::export]
impl CentralRefreshGattCache {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_value(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}
