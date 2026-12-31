//! Projection of one bleng-wire lease. Raw platform, lease, peripheral and
//! attribute identities never cross MCP. Only the daemon owns BLE resources.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use bleng_server::{
    frame::ClientCodec,
    serve::{self, OwnerSource, ServeOptions},
};
use bleng_wire::{
    ClientRequest as Request, NotificationModeRequest, PROTOCOL_VERSION, ScanFilters, ScanState,
    ServerFrame as Frame,
};
use futures_util::{SinkExt, StreamExt};
use rmcp::schemars;
use serde::Serialize;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};
use tokio_util::codec::Framed;

use super::{
    Fault,
    ble::{Ble, Source, cleanup_fault},
};

trait Pipe: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Pipe for T {}

pub(super) fn reference() -> Result<String, Fault> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| Fault::new("identity_unavailable", "Cannot allocate reference"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    source: &'static str,
    platform: String,
    contract_version: u32,
    adapter: Adapter,
    scan_active: bool,
    connection_refs: Vec<String>,
    subscription_refs: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Adapter {
    state: String,
    scan_authorization: String,
    connection_authorization: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Scan {
    source: &'static str,
    rf_evidence: bool,
    count: usize,
    truncated: bool,
    results: Vec<Device>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Device {
    device_ref: String,
    rssi: Option<i16>,
    service_uuids: Vec<String>,
    connectable: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Database {
    characteristics: Vec<Characteristic>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Characteristic {
    characteristic_ref: String,
    service_uuid: String,
    uuid: String,
    readable: bool,
    writable_with_response: bool,
    notifiable: bool,
    indicatable: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Value {
    value_base64: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Subscribed {
    subscription_ref: String,
    actual_mode: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Delivery {
    Value { value_base64: String },
    Quiet,
    Ended { reason: String },
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Released {
    released: bool,
}

#[derive(Clone)]
pub(super) struct Target {
    pub connection: String,
    pub session: String,
    pub characteristic: String,
}

struct Subscription {
    id: String,
    target: Target,
    queue: VecDeque<String>,
    end: Option<String>,
}

pub(super) struct Lease {
    wire: Framed<Box<dyn Pipe>, ClientCodec>,
    host: Option<JoinHandle<Result<(), serve::ServeError>>>,
    source: &'static str,
    service: Option<String>,
    pub devices: BTreeMap<String, String>,
    pub links: BTreeMap<String, String>,
    pub attributes: BTreeMap<String, Target>,
    subscriptions: BTreeMap<String, Subscription>,
}

impl Lease {
    pub async fn open(ble: &Ble) -> Result<Self, Fault> {
        let (pipe, host): (Box<dyn Pipe>, _) = match &ble.source {
            Source::Local(backend) => {
                let (client, server) = tokio::io::duplex(65536);
                let options = ServeOptions {
                    grace: Duration::ZERO,
                    ..Default::default()
                };
                let host = tokio::spawn(serve::serve_stream(
                    OwnerSource::Production(*backend),
                    options,
                    server,
                ));
                (Box::new(client), Some(host))
            }
            #[cfg(unix)]
            Source::Daemon(path) => {
                let socket = tokio::net::UnixStream::connect(path).await.map_err(|_| {
                    Fault::new("daemon_unavailable", "Configured daemon unavailable")
                })?;
                (Box::new(socket), None)
            }
        };
        Ok(Self {
            wire: Framed::new(pipe, ClientCodec::new()),
            host,
            source: ble.info.source,
            service: ble.info.service_uuid.clone(),
            devices: BTreeMap::new(),
            links: BTreeMap::new(),
            attributes: BTreeMap::new(),
            subscriptions: BTreeMap::new(),
        })
    }

    pub async fn handshake(&mut self) -> Result<(), Fault> {
        self.send(Request::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await?;
        match self.raw().await? {
            Frame::Hello {
                protocol_version: PROTOCOL_VERSION,
                connections,
                subscriptions,
                ..
            } if connections.is_empty() && subscriptions.is_empty() => Ok(()),
            _ => Err(Fault::transport()),
        }
    }

    pub async fn finish(mut self) -> Result<(), Fault> {
        // Even after local delivery overflow the carrier may still be healthy.
        // Quit explicitly rather than leaving a daemon lease in its grace window.
        let bye = timeout(Duration::from_secs(4), async {
            self.send(Request::Quit).await?;
            while !matches!(self.raw().await?, Frame::Bye) {}
            Ok::<_, Fault>(())
        })
        .await
        .is_ok_and(|reply| reply.is_ok());
        drop(self.wire);
        if let Some(host) = self.host {
            if !matches!(timeout(Duration::from_secs(15), host).await, Ok(Ok(Ok(())))) {
                return Err(cleanup_fault());
            }
        } else if !bye {
            return Err(cleanup_fault());
        }
        Ok(())
    }

    pub async fn send(&mut self, request: Request) -> Result<(), Fault> {
        self.wire
            .send(request)
            .await
            .map_err(|_| Fault::transport())
    }

    async fn raw(&mut self) -> Result<Frame, Fault> {
        self.wire
            .next()
            .await
            .and_then(Result::ok)
            .ok_or_else(Fault::transport)
    }

    fn invalidate(&mut self, connection: &str, session: Option<&str>) {
        let matches = |target: &Target| {
            target.connection == connection && session.is_none_or(|id| id == target.session)
        };
        self.attributes.retain(|_, target| !matches(target));
        self.subscriptions.retain(|_, sub| !matches(&sub.target));
    }

    fn ended(&mut self, connection: &str) {
        self.links.retain(|_, id| id != connection);
        self.invalidate(connection, None);
    }

    // The one-shot CLI can skip observations. A persistent client must route
    // them even when the foreground response belongs to another characteristic.
    pub async fn frame(&mut self) -> Result<Option<Frame>, Fault> {
        match self.raw().await? {
            Frame::Adapter { .. } => {}
            Frame::ConnectionEnded { connection, .. } => self.ended(&connection),
            Frame::GattInvalidated {
                connection,
                session,
            } => self.invalidate(&connection, Some(&session)),
            Frame::Notification {
                subscription,
                connection,
                session,
                characteristic,
                value,
            } => {
                if let Some(sub) = self
                    .subscriptions
                    .values_mut()
                    .find(|s| s.id == subscription)
                {
                    if sub.target.connection != connection
                        || sub.target.session != session
                        || sub.target.characteristic != characteristic
                        || sub.end.is_some()
                    {
                        return Err(Fault::transport());
                    }
                    if sub.queue.len() >= 32 || value.len() > 1024 {
                        return Err(Fault {
                            code: "delivery_overflow".into(),
                            message: "Notification budget exceeded; lease revoked",
                            ..Fault::transport()
                        });
                    }
                    sub.queue.push_back(value);
                }
            }
            Frame::NotificationEnded {
                subscription,
                reason,
            } => {
                if let Some(sub) = self
                    .subscriptions
                    .values_mut()
                    .find(|s| s.id == subscription)
                {
                    sub.end = Some(reason.to_string());
                }
            }
            frame => return Ok(Some(frame)),
        }
        Ok(None)
    }

    pub fn checked(frame: Frame) -> Result<Frame, Fault> {
        match frame {
            Frame::Error {
                failure, category, ..
            } => {
                let unknown = failure.code == "bleng.timeout";
                Err(Fault {
                    domain: failure.domain.to_string(),
                    code: failure.code,
                    message: "BLE request failed; inspect domain and code",
                    retryable: false,
                    outcome_unknown: unknown,
                    retire: matches!(
                        category,
                        bleng_wire::ErrorCategory::Protocol | bleng_wire::ErrorCategory::Identity
                    ),
                })
            }
            Frame::Busy { .. } => Err(Fault::new("scan_busy", "Another lease owns the scan")),
            other => Ok(other),
        }
    }

    pub async fn next(&mut self) -> Result<Frame, Fault> {
        loop {
            if let Some(frame) = self.frame().await? {
                return Self::checked(frame);
            }
        }
    }

    pub async fn status(&mut self) -> Result<Status, Fault> {
        self.send(Request::Status).await?;
        let Frame::Hello {
            platform,
            contract_version,
            adapter,
            scan,
            connections,
            ..
        } = self.next().await?
        else {
            return Err(Fault::transport());
        };
        for id in self
            .links
            .values()
            .filter(|id| !connections.contains(id))
            .cloned()
            .collect::<Vec<_>>()
        {
            self.ended(&id);
        }
        Ok(Status {
            source: self.source,
            platform: platform.to_string(),
            contract_version,
            adapter: Adapter {
                state: adapter.state.to_string(),
                scan_authorization: adapter.scan_authorization.to_string(),
                connection_authorization: adapter.connection_authorization.to_string(),
            },
            scan_active: !matches!(scan, ScanState::Idle),
            connection_refs: self.links.keys().cloned().collect(),
            subscription_refs: self.subscriptions.keys().cloned().collect(),
        })
    }

    pub async fn scan(&mut self, duration: u64) -> Result<Scan, Fault> {
        let filters = ScanFilters {
            service_uuids: self.service.iter().cloned().collect(),
            ..Default::default()
        };
        self.send(Request::ScanStart {
            millis: Some(duration),
            filters,
        })
        .await?;
        let Frame::ScanStarted { session } = self.next().await? else {
            return Err(Fault::transport());
        };
        self.devices.clear();
        let mut results = Vec::new();
        let mut truncated = false;
        loop {
            match self.next().await? {
                Frame::Event {
                    peripheral,
                    rssi,
                    services,
                    connectable,
                    ..
                } => {
                    if self
                        .service
                        .as_ref()
                        .is_some_and(|uuid| !services.contains(uuid))
                        || self.devices.values().any(|id| *id == peripheral)
                    {
                        continue;
                    }
                    if results.len() == 32 {
                        truncated = true;
                        continue;
                    }
                    let device_ref = reference().map_err(|_| Fault::transport())?;
                    self.devices.insert(device_ref.clone(), peripheral);
                    let service_uuids = services
                        .into_iter()
                        .filter(|uuid| self.service.as_ref().is_none_or(|s| s == uuid))
                        .take(32)
                        .collect();
                    results.push(Device {
                        device_ref,
                        rssi,
                        service_uuids,
                        connectable,
                    });
                }
                Frame::ScanDone { session: id } if id == session => break,
                _ => return Err(Fault::transport()),
            }
        }
        Ok(Scan {
            source: self.source,
            rf_evidence: false,
            count: results.len(),
            truncated,
            results,
        })
    }

    pub async fn disconnect(&mut self, key: String) -> Result<Released, Fault> {
        let id = self.links.get(&key).ok_or_else(Fault::stale)?.clone();
        self.send(Request::Disconnect {
            connection: id.clone(),
        })
        .await?;
        match self.next().await? {
            Frame::Disconnected { connection } if connection == id => self.ended(&id),
            _ => return Err(Fault::transport()),
        }
        Ok(Released { released: true })
    }

    pub async fn discover(&mut self, key: String) -> Result<Database, Fault> {
        let id = self.links.get(&key).ok_or_else(Fault::stale)?.clone();
        self.send(Request::DiscoverGatt {
            connection: id.clone(),
        })
        .await?;
        let Frame::Gatt {
            connection,
            session,
            services,
        } = self.next().await?
        else {
            return Err(Fault::transport());
        };
        if id != connection {
            return Err(Fault::transport());
        }
        self.invalidate(&connection, None);
        let mut characteristics = Vec::new();
        let mut targets = BTreeMap::new();
        for service in services {
            if self
                .service
                .as_ref()
                .is_some_and(|uuid| *uuid != service.uuid.value)
            {
                continue;
            }
            for item in service.characteristics {
                if characteristics.len() >= 128 {
                    return Err(Fault::new(
                        "topology_limit",
                        "More than 128 characteristics; narrow the allowed service",
                    ));
                }
                let characteristic_ref = reference()?;
                targets.insert(
                    characteristic_ref.clone(),
                    Target {
                        connection: connection.clone(),
                        session: session.clone(),
                        characteristic: item.id.value.to_string(),
                    },
                );
                let p = item.properties;
                characteristics.push(Characteristic {
                    characteristic_ref,
                    service_uuid: service.uuid.to_string(),
                    uuid: item.uuid.value,
                    readable: p.readable,
                    writable_with_response: p.writable_with_response,
                    notifiable: p.notifiable,
                    indicatable: p.indicatable,
                });
            }
        }
        self.attributes.extend(targets);
        Ok(Database { characteristics })
    }

    pub async fn read(&mut self, key: String) -> Result<Value, Fault> {
        let t = self.attributes.get(&key).ok_or_else(Fault::stale)?.clone();
        self.send(Request::ReadCharacteristic {
            connection: t.connection.clone(),
            session: t.session.clone(),
            characteristic: t.characteristic.clone(),
        })
        .await?;
        match self.next().await? {
            Frame::Read {
                connection,
                session,
                characteristic,
                value,
            } if connection == t.connection
                && session == t.session
                && characteristic == t.characteristic =>
            {
                Ok(Value {
                    value_base64: value,
                })
            }
            _ => Err(Fault::transport()),
        }
    }

    pub async fn subscribe(&mut self, key: String) -> Result<Subscribed, Fault> {
        if self.subscriptions.len() >= 16 {
            return Err(Fault::new(
                "subscription_limit",
                "Release a subscription first",
            ));
        }
        let t = self.attributes.get(&key).ok_or_else(Fault::stale)?.clone();
        let subscription_ref = reference()?;
        self.send(Request::Subscribe {
            connection: t.connection.clone(),
            session: t.session.clone(),
            characteristic: t.characteristic.clone(),
            mode: NotificationModeRequest::PlatformDefault,
        })
        .await?;
        match self.next().await? {
            Frame::Subscribed {
                connection,
                session,
                characteristic,
                subscription,
                actual_mode,
            } if connection == t.connection
                && session == t.session
                && characteristic == t.characteristic =>
            {
                self.subscriptions.insert(
                    subscription_ref.clone(),
                    Subscription {
                        id: subscription,
                        target: t,
                        queue: VecDeque::new(),
                        end: None,
                    },
                );
                Ok(Subscribed {
                    subscription_ref,
                    actual_mode: actual_mode.map(|mode| mode.to_string()),
                })
            }
            _ => Err(Fault::transport()),
        }
    }

    pub async fn receive(&mut self, key: String, millis: u64) -> Result<Delivery, Fault> {
        let deadline = Instant::now() + Duration::from_millis(millis);
        loop {
            let sub = self.subscriptions.get_mut(&key).ok_or_else(Fault::stale)?;
            if let Some(value_base64) = sub.queue.pop_front() {
                return Ok(Delivery::Value { value_base64 });
            }
            if let Some(reason) = sub.end.take() {
                self.subscriptions.remove(&key);
                return Ok(Delivery::Ended { reason });
            }
            if Instant::now() >= deadline {
                return Ok(Delivery::Quiet);
            }
            match timeout_at(deadline, self.frame()).await {
                Err(_) => return Ok(Delivery::Quiet),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => return Err(error),
                Ok(Ok(Some(_))) => return Err(Fault::transport()),
            }
        }
    }

    pub async fn unsubscribe(&mut self, key: String) -> Result<Released, Fault> {
        let sub = self.subscriptions.get(&key).ok_or_else(Fault::stale)?;
        let id = sub.id.clone();
        self.send(Request::Unsubscribe {
            connection: sub.target.connection.clone(),
            session: sub.target.session.clone(),
            subscription: id.clone(),
        })
        .await?;
        match self.next().await? {
            Frame::Unsubscribed { subscription } if subscription == id => {
                self.subscriptions.remove(&key);
                Ok(Released { released: true })
            }
            _ => Err(Fault::transport()),
        }
    }
}
