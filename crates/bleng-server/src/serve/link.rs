//! Link facts, connection parameters and bonding.

use super::*;
use bleng_core::{ConnectionPriority, PhyPreference};

impl SessionContext<'_> {
    pub(super) async fn read_rssi(&self, id: ConnectionId) -> Result<ServerFrame, RequestError> {
        let rssi = self.wait(self.daemon.bleng.begin_read_rssi(id)).await?;
        Ok(ServerFrame::Rssi {
            connection: id.value.to_string(),
            rssi,
        })
    }

    pub(super) async fn mtu(
        &self,
        id: ConnectionId,
        requested: Option<u16>,
    ) -> Result<ServerFrame, RequestError> {
        let bleng = &self.daemon.bleng;
        let op = match requested {
            Some(mtu) => bleng.begin_request_mtu(id, mtu),
            None => bleng.begin_query_mtu(id),
        };
        Ok(mtu_frame(id.value, self.wait(op).await?))
    }

    pub(super) async fn phy(
        &self,
        id: ConnectionId,
        requested: Option<PhyPreference>,
    ) -> Result<ServerFrame, RequestError> {
        let bleng = &self.daemon.bleng;
        let op = match requested {
            Some(preference) => bleng.begin_request_phy(id, preference),
            None => bleng.begin_query_phy(id),
        };
        Ok(phy_frame(id.value, self.wait(op).await?))
    }

    pub(super) async fn set_priority(
        &self,
        id: ConnectionId,
        priority: ConnectionPriority,
    ) -> Result<ServerFrame, RequestError> {
        self.wait(
            self.daemon
                .bleng
                .begin_set_connection_priority(id, priority),
        )
        .await?;
        Ok(ServerFrame::PrioritySet {
            connection: id.value.to_string(),
            priority,
        })
    }

    pub(super) async fn create_bond(
        &self,
        id: ConnectionId,
        pin: Option<String>,
        timeout_ms: Option<u32>,
    ) -> Result<ServerFrame, RequestError> {
        let timeout = resolve_timeout(timeout_ms, BOND_TIMEOUT_MS)?;
        let state = self
            .slot
            .wait(
                self.daemon,
                self.daemon.bleng.begin_create_bond(id, pin),
                timeout,
            )
            .await?;
        Ok(ServerFrame::BondState {
            connection: id.value.to_string(),
            state,
        })
    }

    pub(super) async fn remove_bond(&self, id: ConnectionId) -> Result<ServerFrame, RequestError> {
        let state = self.wait(self.daemon.bleng.begin_remove_bond(id)).await?;
        Ok(ServerFrame::BondState {
            connection: id.value.to_string(),
            state,
        })
    }
}
