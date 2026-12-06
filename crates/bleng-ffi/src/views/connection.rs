//! Connect, disconnect, and retained link-end observation capabilities.

use std::sync::{Arc, Weak};

use bleng::failure::connection_lane_failure;
use bleng::lanes::{ConnectionEnd, ConnectionLane};
use bleng::{ConnectOperation, DisconnectOperation};
use bleng_core::{
    CancelOutcome, ConnectionEndReason, ConnectionId, FailureDomain, OperationFailure,
};

use crate::central::Central;
use crate::failure::{
    BlengFfiError, ble_failure, bleng_failure, cancel_op, unavailable_failure, validate_timeout,
    wait_unit, wait_value,
};
use crate::views::ConnectionBinding;
use crate::views::scan::CentralPeripheral;

/// One connection's retained terminal.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignConnectionEnd {
    pub reason: ConnectionEndReason,
    pub failure: Option<OperationFailure>,
}

/// Single-consumer connect result with independent cancellation.
#[derive(uniffi::Object)]
pub struct CentralConnect {
    central: Weak<Central>,
    owner_id: u64,
    operation: Arc<ConnectOperation>,
    lane: Arc<ConnectionLane>,
    local_name: Option<String>,
}

/// Owner-bound connection capability.
#[derive(uniffi::Object)]
pub struct CentralConnection {
    pub(crate) central: Weak<Central>,
    pub(crate) owner_id: u64,
    pub(crate) id: ConnectionId,
    lane: Arc<ConnectionLane>,
    operation: Arc<ConnectOperation>,
    local_name: Option<String>,
}

impl CentralConnection {
    pub(crate) fn connection_binding(&self) -> ConnectionBinding {
        ConnectionBinding {
            central: self.central.clone(),
            owner_id: self.owner_id,
            connection: self.id,
        }
    }
}

/// Single-consumer disconnect result with independent cancellation.
#[derive(uniffi::Object)]
pub struct CentralDisconnect {
    operation: Arc<DisconnectOperation>,
}

#[uniffi::export]
impl CentralPeripheral {
    /// Submits through this peripheral's central while its mutex guards against concurrent close.
    pub fn begin_connect(&self, auto_connect: bool) -> Result<Arc<CentralConnect>, BlengFfiError> {
        let central = self
            .central
            .upgrade()
            .ok_or_else(|| BlengFfiError::from(unavailable_failure()))?;
        let handoff = central.submit(|bleng| bleng.begin_connect_lane(self.id, auto_connect))?;
        Ok(Arc::new(CentralConnect {
            central: self.central.clone(),
            owner_id: self.owner_id,
            operation: handoff.operation,
            lane: handoff.lane,
            local_name: self.local_name.clone(),
        }))
    }
}

#[uniffi::export]
impl CentralConnect {
    pub async fn wait(&self, timeout_ms: u32) -> Result<Arc<CentralConnection>, BlengFfiError> {
        let id = wait_value(&self.operation, timeout_ms).await?;
        Ok(Arc::new(CentralConnection {
            central: self.central.clone(),
            owner_id: self.owner_id,
            id,
            lane: Arc::clone(&self.lane),
            operation: Arc::clone(&self.operation),
            local_name: self.local_name.clone(),
        }))
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

#[uniffi::export]
impl CentralConnection {
    pub fn same_connection(&self, other: Arc<Self>) -> bool {
        self.owner_id == other.owner_id && self.id == other.id
    }

    pub fn is_connected(&self) -> bool {
        self.lane.is_connected()
    }

    pub fn local_name(&self) -> Option<String> {
        self.local_name.clone()
    }

    pub fn begin_disconnect(&self) -> Result<Arc<CentralDisconnect>, BlengFfiError> {
        let operation = self
            .connection_binding()
            .submit(|bleng, id| bleng.begin_disconnect(id))?;
        Ok(Arc::new(CentralDisconnect { operation }))
    }

    /// The one terminal this link has, retained after it happens.
    pub async fn await_end(&self, timeout_ms: u32) -> Result<ForeignConnectionEnd, BlengFfiError> {
        let timeout_ms = validate_timeout(timeout_ms)?;
        let lane = Arc::clone(&self.lane);
        match self
            .operation
            .observe_with_timeout(timeout_ms, async move { lane.next_end().await })
            .await
        {
            Ok(Ok(end)) => Ok(foreign_end(end)),
            Ok(Err(error)) => Err(BlengFfiError::from(connection_lane_failure(error))),
            Err(error) => Err(BlengFfiError::from(bleng_failure(
                FailureDomain::Observation,
                error,
            ))),
        }
    }
}

#[uniffi::export]
impl CentralDisconnect {
    pub async fn wait(&self, timeout_ms: u32) -> Result<(), BlengFfiError> {
        wait_unit(&self.operation, timeout_ms).await
    }

    pub async fn cancel(&self) -> Result<CancelOutcome, BlengFfiError> {
        cancel_op(&self.operation).await
    }
}

fn foreign_end(end: ConnectionEnd) -> ForeignConnectionEnd {
    ForeignConnectionEnd {
        reason: end.reason,
        failure: end
            .error
            .map(|error| ble_failure(FailureDomain::Operation, "ble", error)),
    }
}
