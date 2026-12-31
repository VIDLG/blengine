//! One reader per lease. Route unsolicited observations while exchanging typed requests.

use bleng_wire::{
    CancelOutcome, ClientRequest as Request, NotificationMode, NotificationModeRequest,
    OperationKind, PROTOCOL_VERSION, ScanFilters, ScanState, ServerFrame as Frame,
};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

use crate::{
    CharacteristicTarget, ClientError, HelloReport, Session, SubscriptionEvent, decode_value,
    reject_error_frame,
};

fn unexpected() -> ClientError {
    ClientError::Protocol("unexpected response on the current lease".into())
}

impl HelloReport {
    pub(crate) fn decode(frame: Frame) -> Result<Self, ClientError> {
        let Frame::Hello {
            protocol_version: PROTOCOL_VERSION,
            backend,
            client_id,
            contract_version,
            platform,
            adapter,
            scan,
            connections,
            ..
        } = frame
        else {
            return Err(unexpected());
        };
        if !matches!(backend.as_str(), "apple" | "android" | "fake" | "custom") {
            return Err(unexpected());
        }
        Ok(Self {
            backend,
            client_id,
            contract_version,
            platform,
            adapter,
            scan_session: match scan {
                ScanState::Idle => None,
                ScanState::Active { session } => Some(session),
            },
            connections,
        })
    }
}

impl CharacteristicTarget<'_> {
    pub(crate) fn matches(&self, connection: &str, session: &str, characteristic: &str) -> bool {
        self.connection == connection
            && self.gatt_session == session
            && self.characteristic == characteristic
    }
}

struct Subscription {
    connection: String,
    session: String,
    characteristic: String,
    ended: bool,
}

#[derive(Default)]
pub(crate) struct Inbox {
    databases: BTreeMap<String, String>,
    subscriptions: BTreeMap<String, Subscription>,
    pending: VecDeque<(String, SubscriptionEvent)>,
    overflowed: bool,
}

impl Inbox {
    pub(crate) fn discovered(&mut self, connection: &str, session: &str) {
        self.databases.insert(connection.into(), session.into());
    }

    pub(crate) fn revoke_gatt(&mut self, connection: &str) {
        // The independent notification pump can deliver already accepted values
        // and its own terminal after the link or database is gone. Keep its ID
        // until the client consumes that end or explicitly discards the lane.
        self.databases.remove(connection);
    }

    pub(crate) fn remove_subscription(&mut self, id: &str) {
        self.subscriptions.remove(id);
        self.pending.retain(|(key, _)| key != id);
    }

    fn queue(&mut self, id: String, event: SubscriptionEvent) -> Result<(), ClientError> {
        // Leave room for a retained terminal after the last value in each lane.
        if self.pending.len() >= 16 * 33
            || (matches!(event, SubscriptionEvent::Notification { .. })
                && self.pending.iter().filter(|(key, _)| key == &id).count() >= 32)
        {
            self.overflowed = true;
            return Err(ClientError::DeliveryOverflow);
        }
        self.pending.push_back((id, event));
        Ok(())
    }
}

pub struct Advertisement {
    pub peripheral: String,
    pub rssi: Option<i16>,
    pub services: Vec<String>,
    pub connectable: Option<bool>,
}

pub struct ScanReport {
    pub rows: Vec<Advertisement>,
    pub truncated: bool,
}

impl Session {
    pub fn has_gatt(&self, connection: &str, session: &str) -> bool {
        self.events
            .databases
            .get(connection)
            .is_some_and(|id| id == session)
    }

    pub fn has_subscription(&self, id: &str) -> bool {
        self.events.subscriptions.contains_key(id)
    }

    async fn route_one(&mut self) -> Result<Option<Frame>, ClientError> {
        if self.events.overflowed {
            return Err(ClientError::DeliveryOverflow);
        }
        match self.channel.receive().await? {
            Frame::Adapter { adapter } => self.hello.adapter = adapter,
            Frame::ConnectionEnded { connection, .. } => {
                self.events.revoke_gatt(&connection);
                self.hello.connections.retain(|id| id != &connection);
            }
            Frame::GattInvalidated {
                connection,
                session,
            } => {
                if self.has_gatt(&connection, &session) {
                    self.events.revoke_gatt(&connection);
                }
            }
            Frame::Notification {
                connection,
                session,
                characteristic,
                subscription,
                value,
            } => {
                let Some(sub) = self.events.subscriptions.get(&subscription) else {
                    return Ok(None);
                };
                if sub.connection != connection
                    || sub.session != session
                    || sub.characteristic != characteristic
                    || sub.ended
                    || value.len() > 1024
                {
                    return Err(unexpected());
                }
                self.events.queue(
                    subscription,
                    SubscriptionEvent::Notification {
                        characteristic,
                        value: decode_value(&value)?,
                    },
                )?;
            }
            Frame::NotificationEnded {
                subscription,
                reason,
            } => {
                if let Some(sub) = self.events.subscriptions.get_mut(&subscription) {
                    if sub.ended {
                        return Err(unexpected());
                    }
                    sub.ended = true;
                    self.events
                        .queue(subscription, SubscriptionEvent::Ended { reason })?;
                } else if self.events.subscriptions.is_empty() {
                    // The one-shot stream may be awaiting the last end after invalidation.
                    return Ok(Some(Frame::NotificationEnded {
                        subscription,
                        reason,
                    }));
                }
            }
            frame => return Ok(Some(frame)),
        }
        Ok(None)
    }

    pub(crate) async fn next_response(&mut self) -> Result<Frame, ClientError> {
        loop {
            match self.route_one().await? {
                Some(Frame::ScanDone {
                    failure: Some(failure),
                    ..
                }) => {
                    return Err(ClientError::Daemon(Box::new(crate::DaemonFailure {
                        category: bleng_wire::ErrorCategory::Host,
                        failure,
                    })));
                }
                Some(Frame::NotificationEnded { .. }) | None => {}
                Some(frame) => return Ok(frame),
            }
        }
    }

    /// The status reply orders preceding revocations before a cached view is reused.
    pub async fn refresh(&mut self, budget: Duration) -> Result<&HelloReport, ClientError> {
        let report = self
            .exchange(Request::Status, budget, |frame| {
                HelloReport::decode(frame).map(Some)
            })
            .await?;
        if report.client_id != self.hello.client_id || report.backend != self.hello.backend {
            return Err(unexpected());
        }
        for id in &self.hello.connections {
            if !report.connections.contains(id) {
                self.events.revoke_gatt(id);
            }
        }
        self.hello = report;
        Ok(&self.hello)
    }

    /// A bounded, exclusive scan. Never join another lease's broader scan on Busy.
    pub async fn scan(
        &mut self,
        millis: u64,
        service: Option<&str>,
    ) -> Result<ScanReport, ClientError> {
        let filters = ScanFilters {
            service_uuids: service.into_iter().map(str::to_owned).collect(),
            ..Default::default()
        };
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(millis).saturating_add(Duration::from_secs(24)))
            .ok_or(ClientError::Timeout)?;
        self.send(Request::ScanStart {
            millis: Some(millis),
            filters,
        })
        .await?;
        let session = match self
            .next(deadline.saturating_duration_since(Instant::now()))
            .await?
        {
            Frame::Busy { .. } => return Err(ClientError::ScanBusy),
            Frame::ScanStarted { session } => session,
            _ => return Err(unexpected()),
        };
        let mut rows = Vec::<Advertisement>::new();
        let mut truncated = false;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ClientError::Timeout);
            }
            match self.next(remaining).await? {
                Frame::Event {
                    peripheral,
                    rssi,
                    services,
                    connectable,
                    ..
                } => {
                    if service.is_some_and(|uuid| !services.iter().any(|s| s == uuid))
                        || rows.iter().any(|row| row.peripheral == peripheral)
                    {
                        continue;
                    }
                    if rows.len() == 32 {
                        truncated = true;
                        continue;
                    }
                    let services = services
                        .into_iter()
                        .filter(|s| service.is_none_or(|uuid| s == uuid))
                        .take(32)
                        .collect();
                    rows.push(Advertisement {
                        peripheral,
                        rssi,
                        services,
                        connectable,
                    });
                }
                Frame::ScanDone {
                    session: id,
                    failure: None,
                } if id == session => {
                    return Ok(ScanReport { rows, truncated });
                }
                _ => return Err(unexpected()),
            }
        }
    }

    /// Cancellation names exactly this request. Drain both receipts, in either order,
    /// before allowing another exchange on the same stream.
    pub async fn connect_cancellable(
        &mut self,
        peripheral: String,
        id: String,
        cancel: CancellationToken,
        mut on_cancel: impl FnMut(Result<CancelOutcome, ClientError>),
    ) -> Result<String, ClientError> {
        self.send(Request::Connect {
            request_id: Some(id.clone()),
            peripheral,
            auto_connect: false,
            timeout_ms: None,
        })
        .await?;
        let mut sent = false;
        let mut ack = false;
        let mut terminal = None;
        loop {
            let frame = tokio::select! {
                () = cancel.cancelled(), if !sent => {
                    sent = true;
                    self.send(Request::Cancel {request_id:Some(id.clone()),operation:Some(OperationKind::Connect)}).await?;
                    continue;
                }
                frame = self.next_response() => frame?,
            };
            match frame {
                Frame::CancelResult {
                    request_id: Some(key),
                    outcome,
                    ..
                } if sent && !ack && key == id => {
                    on_cancel(Ok(outcome));
                    ack = true;
                }
                Frame::Error {
                    cancel_request_id: Some(key),
                    category,
                    failure,
                    ..
                } if sent && !ack && key == id => {
                    on_cancel(Err(ClientError::Daemon(Box::new(crate::DaemonFailure {
                        category,
                        failure,
                    }))));
                    ack = true;
                }
                Frame::Connected {
                    request_id: Some(key),
                    connection,
                } if key == id && terminal.is_none() => {
                    self.hello.connections.push(connection.clone());
                    terminal = Some(Ok(connection));
                }
                Frame::Error {
                    request_id: Some(key),
                    category,
                    failure,
                    ..
                } if key == id && terminal.is_none() => {
                    terminal = Some(Err(ClientError::Daemon(Box::new(crate::DaemonFailure {
                        category,
                        failure,
                    }))));
                }
                _ => return Err(unexpected()),
            }
            if (!sent || ack)
                && let Some(result) = terminal.take()
            {
                return result;
            }
        }
    }

    pub async fn subscribe_with_mode(
        &mut self,
        target: CharacteristicTarget<'_>,
        mode: NotificationModeRequest,
        budget: Duration,
    ) -> Result<(String, Option<NotificationMode>), ClientError> {
        if self.events.subscriptions.len() >= 16 {
            return Err(ClientError::DeliveryOverflow);
        }
        let (id, mode) = self
            .exchange(
                Request::Subscribe {
                    connection: target.connection.into(),
                    session: target.gatt_session.into(),
                    characteristic: target.characteristic.into(),
                    mode,
                },
                budget,
                |frame| match frame {
                    Frame::Subscribed {
                        connection,
                        session,
                        characteristic,
                        subscription,
                        actual_mode,
                    } if target.matches(&connection, &session, &characteristic) => {
                        Ok(Some((subscription, actual_mode)))
                    }
                    _ => Ok(None),
                },
            )
            .await?;
        self.events.subscriptions.insert(
            id.clone(),
            Subscription {
                connection: target.connection.into(),
                session: target.gatt_session.into(),
                characteristic: target.characteristic.into(),
                ended: false,
            },
        );
        Ok((id, mode))
    }

    pub async fn receive_notification(
        &mut self,
        id: Option<&str>,
        budget: Duration,
    ) -> Result<SubscriptionEvent, ClientError> {
        let deadline = Instant::now()
            .checked_add(budget)
            .ok_or(ClientError::Timeout)?;
        loop {
            if self.events.overflowed {
                return Err(ClientError::DeliveryOverflow);
            }
            if let Some(pos) = self
                .events
                .pending
                .iter()
                .position(|(key, _)| id.is_none_or(|wanted| wanted == key))
            {
                let (key, event) = self
                    .events
                    .pending
                    .remove(pos)
                    .expect("position in pending queue");
                if matches!(event, SubscriptionEvent::Ended { .. }) {
                    self.events.remove_subscription(&key);
                }
                return Ok(event);
            }
            if id.is_some_and(|key| !self.has_subscription(key)) {
                return Err(ClientError::SubscriptionExpired);
            }
            if Instant::now() >= deadline {
                return Err(ClientError::Timeout);
            }
            if let Some(frame) = timeout_at(deadline, self.route_one())
                .await
                .map_err(|_| ClientError::Timeout)??
            {
                match reject_error_frame(frame)? {
                    Frame::NotificationEnded { reason, .. } if id.is_none() => {
                        return Ok(SubscriptionEvent::Ended { reason });
                    }
                    Frame::Event { .. } | Frame::ScanDone { .. } | Frame::StopRequested { .. } => {}
                    _ => return Err(unexpected()),
                }
            }
        }
    }
}
