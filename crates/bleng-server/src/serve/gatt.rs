//! GATT discovery and I/O. Notifications use the same validated characteristic address.

use super::*;
use bleng::lanes::GattSessionValidity;
use bleng_core::WriteType;

impl Daemon {
    pub(super) fn invalidate_gatt(
        &self,
        owner: &str,
        lease_id: u64,
        connection: u64,
        session: GattSessionId,
    ) -> LeaseSend {
        let state = self.lock_state();
        let Some(lease) = state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
        else {
            return LeaseSend::Gone;
        };
        let Some(link) = lease.connections.get(&connection) else {
            return LeaseSend::Gone;
        };
        if !link
            .gatt
            .borrow()
            .as_ref()
            .is_some_and(|(id, _)| *id == session)
        {
            return LeaseSend::Unavailable;
        }
        link.gatt.send_replace(None);
        lease.try_send(ServerFrame::GattInvalidated {
            connection: connection.to_string(),
            session: session.value.to_string(),
        })
    }
}

fn decode(value: &str) -> Result<Vec<u8>, String> {
    base64_decode(value).ok_or_else(|| "value must be base64".to_owned())
}

impl Attribute {
    pub(super) fn ids(self) -> (ConnectionId, GattSessionId, GattCharacteristicId) {
        (
            ConnectionId {
                value: self.connection,
            },
            GattSessionId {
                value: self.session,
            },
            GattCharacteristicId {
                value: self.characteristic,
            },
        )
    }
}

impl SessionContext<'_> {
    pub(super) fn attribute(
        &self,
        connection: &str,
        session: &str,
        characteristic: &str,
    ) -> Result<Attribute, String> {
        let connection = self.connection(connection)?.value;
        let [session, characteristic] =
            parse_ids([("session", session), ("characteristic", characteristic)])?;
        Ok(Attribute {
            connection,
            session,
            characteristic,
        })
    }

    pub(super) async fn discover(&self, id: ConnectionId) -> Result<Control, RequestError> {
        let _claim = self
            .daemon
            .claim_link_change(self.current, *self.lease_id, self.session_token, id.value)
            .await?;
        let handoff = self.daemon.bleng.begin_discover_gatt_lane(id)?;
        let database = self.wait(Ok(handoff.operation)).await?;
        let session = database.gatt_session_id;
        let frame = ServerFrame::Gatt {
            connection: id.value.to_string(),
            session: session.value.to_string(),
            services: database.services,
        };
        Ok(self
            .publish_gatt(id, Some((session, handoff.validity)), frame)
            .await)
    }

    pub(super) async fn refresh_gatt(&self, id: ConnectionId) -> Result<Control, RequestError> {
        let _claim = self
            .daemon
            .claim_link_change(self.current, *self.lease_id, self.session_token, id.value)
            .await?;
        self.wait(self.daemon.bleng.begin_refresh_gatt_cache(id))
            .await?;
        let frame = ServerFrame::GattCacheRefreshed {
            connection: id.value.to_string(),
        };
        Ok(self.publish_gatt(id, None, frame).await)
    }

    async fn publish_gatt(
        &self,
        id: ConnectionId,
        current: Option<(GattSessionId, GattSessionValidity)>,
        frame: ServerFrame,
    ) -> Control {
        let Ok(permit) = self.tx.reserve().await else {
            return Control::Abrupt;
        };
        let state = self.daemon.lock_state();
        let Some(link) = state
            .leases
            .get(self.current.as_str())
            .filter(|lease| {
                lease.lease_id == *self.lease_id && lease.session_token == self.session_token
            })
            .and_then(|lease| lease.connections.get(&id.value))
        else {
            return Control::Close;
        };
        // Publish first, even if the retained revocation raced the discovery result.
        permit.send(frame);
        link.gatt.send_replace(current);
        Control::Continue
    }

    pub(super) async fn read_attribute(
        &self,
        target: Attribute,
        descriptor: Option<&str>,
    ) -> Result<ServerFrame, RequestError> {
        let (link, session, characteristic) = target.ids();
        let bleng = &self.daemon.bleng;
        if let Some(raw) = descriptor {
            let id = GattDescriptorId {
                value: parse_id("descriptor", raw)?,
            };
            let value = self
                .wait(bleng.begin_read_descriptor(link, session, characteristic, id))
                .await?;
            Ok(ServerFrame::DescriptorRead {
                connection: target.connection.to_string(),
                session: target.session.to_string(),
                characteristic: target.characteristic.to_string(),
                descriptor: id.value.to_string(),
                value: base64_encode(&value),
            })
        } else {
            let value = self
                .wait(bleng.begin_read_characteristic(link, session, characteristic))
                .await?;
            Ok(ServerFrame::Read {
                connection: target.connection.to_string(),
                session: target.session.to_string(),
                characteristic: target.characteristic.to_string(),
                value: base64_encode(&value),
            })
        }
    }

    pub(super) async fn write_characteristic(
        &self,
        target: Attribute,
        value: &str,
        kind: WriteType,
    ) -> Result<ServerFrame, RequestError> {
        let (link, session, characteristic) = target.ids();
        self.wait(self.daemon.bleng.begin_write_characteristic(
            link,
            session,
            characteristic,
            decode(value)?,
            kind,
        ))
        .await?;
        Ok(ServerFrame::Written {
            connection: target.connection.to_string(),
            session: target.session.to_string(),
            characteristic: target.characteristic.to_string(),
        })
    }

    pub(super) async fn write_descriptor(
        &self,
        target: Attribute,
        descriptor: &str,
        value: &str,
    ) -> Result<ServerFrame, RequestError> {
        let (link, session, characteristic) = target.ids();
        let id = GattDescriptorId {
            value: parse_id("descriptor", descriptor)?,
        };
        self.wait(self.daemon.bleng.begin_write_descriptor(
            link,
            session,
            characteristic,
            id,
            decode(value)?,
        ))
        .await?;
        Ok(ServerFrame::DescriptorWritten {
            connection: target.connection.to_string(),
            session: target.session.to_string(),
            characteristic: target.characteristic.to_string(),
            descriptor: id.value.to_string(),
        })
    }
}
