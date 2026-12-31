//! Opaque references and privacy projection for one typed client session.
//! Internal identities never appear in tool schemas, results or error messages.

use bleng_client::{
    self as client, CancelOutcome, Channel, CharacteristicTarget, ClientError,
    NotificationModeRequest, Session, SubscriptionEvent, WriteType, base64_decode, base64_encode,
};
use rmcp::schemars;
use serde::Serialize;
use std::{collections::BTreeMap, time::Duration};
use tokio_util::sync::CancellationToken;

use super::{
    Fault,
    ble::{Ble, Source, cleanup_fault},
};

const EXCHANGE: Duration = Duration::from_secs(15);

impl From<ClientError> for Fault {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Daemon(detail) => Self {
                retryable: false,
                retire: detail.fatal(),
                outcome_unknown: detail.failure.code == "bleng.timeout",
                domain: detail.failure.domain.to_string(),
                code: detail.failure.code,
                message: "BLE request failed; inspect domain and code",
            },
            ClientError::ScanBusy => Self::new("scan_busy", "Another lease owns the scan"),
            ClientError::SubscriptionExpired => Self::stale(),
            ClientError::CleanupUnconfirmed => cleanup_fault(),
            ClientError::BackendUnavailable => Self::new(
                "backend_unavailable",
                "The configured backend cannot open. Check platform support, build features and Bluetooth access.",
            ),
            ClientError::DeliveryOverflow => Self {
                code: "delivery_overflow".into(),
                message: "Notification budget exceeded; lease revoked",
                ..Self::transport()
            },
            ClientError::Io(_) | ClientError::Protocol(_) | ClientError::Timeout => {
                Self::transport()
            }
        }
    }
}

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
    backend: String,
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

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Scan {
    source: &'static str,
    backend: String,
    rf_evidence: bool,
    count: usize,
    truncated: bool,
    results: Vec<Device>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Device {
    #[serde(skip)]
    peripheral: String,
    device_ref: String,
    rssi: Option<i16>,
    service_uuids: Vec<String>,
    connectable: Option<bool>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub(super) struct Database {
    #[serde(skip)]
    session: String,
    characteristics: Vec<Characteristic>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Characteristic {
    #[serde(skip)]
    id: String,
    characteristic_ref: String,
    service_uuid: String,
    uuid: String,
    readable: bool,
    writable_with_response: bool,
    notifiable: bool,
    indicatable: bool,
    descriptors: Vec<Descriptor>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    #[serde(skip)]
    id: String,
    descriptor_ref: String,
    uuid: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Value {
    value_base64: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Rssi {
    rssi: i16,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LinkInfo {
    mtu: Option<u16>,
    maximum_write_with_response: Option<u16>,
    maximum_write_without_response: Option<u16>,
    tx_phy: Option<String>,
    rx_phy: Option<String>,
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

struct Link {
    id: String,
    database: Option<Database>,
}
struct Subscription {
    id: String,
    connection: String,
    session: String,
}

#[derive(Default)]
struct References {
    scan: Option<Scan>,
    links: BTreeMap<String, Link>,
    subscriptions: BTreeMap<String, Subscription>,
}

impl References {
    fn link(&self, key: &str) -> Result<&Link, Fault> {
        self.links.get(key).ok_or_else(Fault::stale)
    }

    fn attributes(&self) -> impl Iterator<Item = (CharacteristicTarget<'_>, &Characteristic)> {
        self.links
            .values()
            .filter_map(|link| Some((&link.id, link.database.as_ref()?)))
            .flat_map(|(id, db)| {
                db.characteristics.iter().map(move |item| {
                    (
                        CharacteristicTarget {
                            connection: id,
                            gatt_session: &db.session,
                            characteristic: &item.id,
                        },
                        item,
                    )
                })
            })
    }

    fn target(&self, key: &str) -> Result<CharacteristicTarget<'_>, Fault> {
        self.attributes()
            .find_map(|(target, item)| (item.characteristic_ref == key).then_some(target))
            .ok_or_else(Fault::stale)
    }
}

pub(super) struct Lease {
    client: Session,
    source: &'static str,
    service: Option<String>,
    refs: References,
}

fn available<T>(result: Result<T, ClientError>) -> Result<Option<T>, Fault> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ClientError::Daemon(detail)) if !detail.fatal() && detail.unsupported() => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Lease {
    pub async fn open(ble: &Ble) -> Result<Self, Fault> {
        let channel = match &ble.source {
            Source::Local(backend) => Channel::private(*backend),
            #[cfg(unix)]
            Source::Daemon(path) => Channel::connect(path)
                .await
                .map_err(|_| Fault::new("daemon_unavailable", "Configured daemon unavailable"))?,
        };
        let client = Session::from_channel(channel, EXCHANGE).await?;
        Ok(Self {
            client,
            source: ble.info.source,
            service: ble.info.service_uuid.clone(),
            refs: References::default(),
        })
    }

    pub async fn finish(self) -> Result<(), Fault> {
        self.client.close_checked().await.map_err(Fault::from)
    }

    pub fn reconcile(&mut self) {
        self.refs.links.retain(|_, link| {
            if link
                .database
                .as_ref()
                .is_some_and(|db| !self.client.has_gatt(&link.id, &db.session))
            {
                link.database = None;
            }
            self.client.hello().connections.contains(&link.id)
        });
        self.refs
            .subscriptions
            .retain(|_, sub| self.client.has_subscription(&sub.id));
    }

    pub async fn status(&mut self) -> Result<Status, Fault> {
        self.client.refresh(EXCHANGE).await?;
        self.reconcile();
        let report = self.client.hello();
        Ok(Status {
            source: self.source,
            backend: report.backend.clone(),
            platform: report.platform.to_string(),
            contract_version: report.contract_version,
            adapter: Adapter {
                state: report.adapter.state.to_string(),
                scan_authorization: report.adapter.scan_authorization.to_string(),
                connection_authorization: report.adapter.connection_authorization.to_string(),
            },
            scan_active: report.scan_session.is_some(),
            connection_refs: self.refs.links.keys().cloned().collect(),
            subscription_refs: self.refs.subscriptions.keys().cloned().collect(),
        })
    }

    pub fn devices(&self) -> Result<Scan, Fault> {
        self.refs
            .scan
            .clone()
            .ok_or_else(|| Fault::new("no_scan", "Run ble_scan first"))
    }

    pub async fn scan(&mut self, duration: u64) -> Result<Scan, Fault> {
        self.refs.scan = None;
        let report = self.client.scan(duration, self.service.as_deref()).await?;
        let results = report
            .rows
            .into_iter()
            .map(|row| {
                Ok(Device {
                    device_ref: reference()?,
                    peripheral: row.peripheral,
                    rssi: row.rssi,
                    connectable: row.connectable,
                    service_uuids: row.services,
                })
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let scan = Scan {
            source: self.source,
            backend: self.client.hello().backend.clone(),
            rf_evidence: false,
            count: results.len(),
            results,
            truncated: report.truncated,
        };
        self.refs.scan = Some(scan.clone());
        Ok(scan)
    }

    pub async fn connect(
        &mut self,
        device: String,
        request: String,
        cancel: CancellationToken,
        on_cancel: impl FnMut(Result<CancelOutcome, ClientError>),
    ) -> Result<String, Fault> {
        if self.refs.links.len() >= 8 {
            return Err(Fault::new("connection_limit", "Disconnect a peer first"));
        }
        let peer = self
            .refs
            .scan
            .as_ref()
            .and_then(|scan| scan.results.iter().find(|row| row.device_ref == device))
            .ok_or_else(Fault::stale)?;
        let key = reference()?;
        let id = self
            .client
            .connect_cancellable(peer.peripheral.clone(), request, cancel, on_cancel)
            .await?;
        self.refs
            .links
            .insert(key.clone(), Link { id, database: None });
        Ok(key)
    }

    pub async fn disconnect(&mut self, key: String) -> Result<Released, Fault> {
        client::disconnect_peer(&mut self.client, &self.refs.link(&key)?.id, EXCHANGE).await?;
        self.refs.links.remove(&key);
        Ok(Released { released: true })
    }

    pub async fn discover(&mut self, key: String) -> Result<Database, Fault> {
        let link = self.refs.links.get_mut(&key).ok_or_else(Fault::stale)?;
        let view = client::discover_gatt(&mut self.client, &link.id, EXCHANGE).await?;
        link.database = None;
        let mut characteristics = Vec::new();
        let mut descriptors_left = 256usize;
        for service in view.services {
            if self
                .service
                .as_ref()
                .is_some_and(|uuid| *uuid != service.uuid.value)
            {
                continue;
            }
            for item in service.characteristics {
                if characteristics.len() >= 128 || item.descriptors.len() > descriptors_left {
                    return Err(Fault::new(
                        "topology_limit",
                        "More than 128 characteristics or 256 descriptors; narrow the service",
                    ));
                }
                descriptors_left -= item.descriptors.len();
                let descriptors = item
                    .descriptors
                    .into_iter()
                    .map(|d| {
                        Ok(Descriptor {
                            id: d.id.value.to_string(),
                            descriptor_ref: reference()?,
                            uuid: d.uuid.value,
                        })
                    })
                    .collect::<Result<Vec<_>, Fault>>()?;
                let p = item.properties;
                characteristics.push(Characteristic {
                    id: item.id.value.to_string(),
                    characteristic_ref: reference()?,
                    service_uuid: service.uuid.to_string(),
                    uuid: item.uuid.value,
                    readable: p.readable,
                    writable_with_response: p.writable_with_response,
                    notifiable: p.notifiable,
                    indicatable: p.indicatable,
                    descriptors,
                });
            }
        }
        let db = Database {
            session: view.session,
            characteristics,
        };
        link.database = Some(db.clone());
        Ok(db)
    }

    pub async fn get_gatt(&mut self, key: String) -> Result<Database, Fault> {
        self.refs.link(&key)?;
        self.client.refresh(EXCHANGE).await?;
        self.reconcile();
        self.refs
            .link(&key)?
            .database
            .clone()
            .ok_or_else(|| Fault::new("no_gatt", "Discover GATT on this link first"))
    }

    pub async fn rssi(&mut self, key: String) -> Result<Rssi, Fault> {
        let rssi = client::read_rssi(&mut self.client, &self.refs.link(&key)?.id, EXCHANGE).await?;
        Ok(Rssi { rssi })
    }

    pub async fn link_info(&mut self, key: String) -> Result<LinkInfo, Fault> {
        let id = &self.refs.link(&key)?.id;
        let mtu = available(client::query_mtu(&mut self.client, id, EXCHANGE).await)?;
        let phy = available(client::query_phy(&mut self.client, id, EXCHANGE).await)?;
        Ok(LinkInfo {
            mtu: mtu.as_ref().and_then(|m| m.mtu),
            maximum_write_with_response: mtu.as_ref().and_then(|m| m.maximum_write_with_response),
            maximum_write_without_response: mtu.and_then(|m| m.maximum_write_without_response),
            tx_phy: phy.as_ref().map(|p| p.tx_phy.to_string()),
            rx_phy: phy.map(|p| p.rx_phy.to_string()),
        })
    }

    pub async fn read(&mut self, key: String) -> Result<Value, Fault> {
        let value =
            client::read_characteristic(&mut self.client, self.refs.target(&key)?, EXCHANGE)
                .await?;
        Ok(Value {
            value_base64: base64_encode(&value),
        })
    }

    pub async fn read_descriptor(&mut self, key: String) -> Result<Value, Fault> {
        let (target, descriptor) = self
            .refs
            .attributes()
            .find_map(|(target, item)| {
                item.descriptors
                    .iter()
                    .find(|d| d.descriptor_ref == key)
                    .map(|d| (target, &d.id))
            })
            .ok_or_else(Fault::stale)?;
        let value = client::read_descriptor(&mut self.client, target, descriptor, EXCHANGE).await?;
        Ok(Value {
            value_base64: base64_encode(&value),
        })
    }

    pub async fn write(&mut self, key: String, value: String) -> Result<(), Fault> {
        let bytes = base64_decode(&value)
            .ok_or_else(|| Fault::new("invalid_value", "Expected canonical base64"))?;
        client::write_characteristic(
            &mut self.client,
            self.refs.target(&key)?,
            &bytes,
            WriteType::WithResponse,
            EXCHANGE,
        )
        .await
        .map_err(|e| {
            let mut error = Fault::from(e);
            if !matches!(error.domain.as_str(), "input" | "submission") {
                error.outcome_unknown = true;
            }
            error
        })
    }

    pub async fn subscribe(&mut self, key: String) -> Result<Subscribed, Fault> {
        if self.refs.subscriptions.len() >= 16 {
            return Err(Fault::new(
                "subscription_limit",
                "Release a subscription first",
            ));
        }
        let subscription_ref = reference()?;
        let target = self.refs.target(&key)?;
        let (id, mode) = self
            .client
            .subscribe_with_mode(target, NotificationModeRequest::PlatformDefault, EXCHANGE)
            .await?;
        let sub = Subscription {
            id,
            connection: target.connection.into(),
            session: target.gatt_session.into(),
        };
        self.refs
            .subscriptions
            .insert(subscription_ref.clone(), sub);
        Ok(Subscribed {
            subscription_ref,
            actual_mode: mode.map(|m| m.to_string()),
        })
    }

    pub async fn receive(&mut self, key: String, millis: u64) -> Result<Delivery, Fault> {
        let sub = self.refs.subscriptions.get(&key).ok_or_else(Fault::stale)?;
        match self
            .client
            .receive_notification(Some(&sub.id), Duration::from_millis(millis))
            .await
        {
            Err(ClientError::Timeout) => Ok(Delivery::Quiet),
            Err(error) => Err(error.into()),
            Ok(SubscriptionEvent::Notification { value, .. }) => Ok(Delivery::Value {
                value_base64: base64_encode(&value),
            }),
            Ok(SubscriptionEvent::Ended { reason }) => Ok(Delivery::Ended {
                reason: reason.to_string(),
            }),
        }
    }

    pub async fn unsubscribe(&mut self, key: String) -> Result<Released, Fault> {
        let sub = self.refs.subscriptions.get(&key).ok_or_else(Fault::stale)?;
        client::unsubscribe(
            &mut self.client,
            &sub.connection,
            &sub.session,
            &sub.id,
            EXCHANGE,
        )
        .await?;
        Ok(Released { released: true })
    }
}
