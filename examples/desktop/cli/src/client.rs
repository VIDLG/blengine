//! One-shot client for an already-running daemon.
//!
//! This is the path an editor plugin takes: connect to the socket the daemon
//! already owns, run one bounded exchange, and leave the lease. It speaks the same
//! typed protocol and framing as every other carrier (`frame::ClientCodec`), so
//! there is no second DTO.
//!
//! A daemon is optional: the one-shot CLI commands that open their own BLE engine
//! do not need this, and this does not need them.

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::UnixStream;
use tokio_util::codec::Framed;

use bleng_server::frame::ClientCodec;
use bleng_wire::{
    AdapterSnapshot, BondState, ClientRequest, ConnectionPriority, DeviceQueryKind, DeviceRecord,
    GattCharacteristic, GattService, MtuInfo, NotificationEndReason, NotificationModeRequest,
    PROTOCOL_VERSION, PhyInfo, PhyPreference, Platform, PlatformErrorDetails, ScanState,
    ServerFrame, WriteType, base64_decode, base64_encode,
};

/// How long one request/response exchange may take before the client gives up. The
/// daemon's own operation timeout is shorter; this only bounds a dead socket.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum ClientError {
    Io(std::io::Error),
    /// The daemon spoke something this client did not expect, or stopped early.
    Protocol(String),
    /// The daemon refused the request (for example a protocol-version mismatch).
    Daemon(String),
    /// Nothing arrived inside the caller's budget. A quiet subscription is not an error.
    Timeout,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Protocol(detail) => write!(formatter, "{detail}"),
            Self::Daemon(detail) => write!(formatter, "the daemon refused the request: {detail}"),
            Self::Timeout => write!(formatter, "timed out waiting for the daemon"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<std::io::Error> for ClientError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Asks a running daemon for its capabilities, adapter state and scan state.
///
/// Opens one short lease (`hello`) and immediately leaves it (`quit`), so the daemon releases
/// the lease instead of waiting out its grace window.
pub async fn status(socket: &Path) -> Result<HelloReport, ClientError> {
    let session = Session::open(socket).await?;
    let report = session.hello().clone();
    session.close().await;
    Ok(report)
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;

// ---------------------------------------------------------------------------
// Durable client session and the typed flows the CLI drives.
//
// Everything a front end needs (status, scan for a peer, connect, discover, read, write,
// subscribe) goes through `Session` once so the CLI and tests share one path: no second DTO,
// no second dispatch.
// ---------------------------------------------------------------------------

/// One bounded client session over a daemon carrier.
pub struct Session {
    framed: Framed<UnixStream, ClientCodec>,
    hello: HelloReport,
}

/// The daemon's `hello`, projected for a front end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloReport {
    pub client_id: String,
    pub contract_version: u32,
    pub platform: Platform,
    /// The daemon's adapter snapshot, the same struct the `adapter` frame carries.
    pub adapter: AdapterSnapshot,
    pub scan_session: Option<String>,
    pub connections: Vec<String>,
}

/// How the caller names the peer it wants.
#[derive(Clone, Debug, Default)]
pub struct PeerSelector {
    /// A peripheral ID from `bleng-desktop discover --json` on this daemon.
    pub peripheral: Option<String>,
    /// A local-name substring; the selector scans until one matches.
    pub name: Option<String>,
    /// How long the name scan may run.
    pub scan_timeout: Duration,
}

/// One discovered GATT database plus the session id the backend assigned it.
#[derive(Clone, Debug)]
pub struct GattView {
    pub session: String,
    pub services: Vec<GattService>,
}

/// Address of one GATT characteristic within a discovered session.
#[derive(Clone, Copy, Debug)]
pub struct CharacteristicTarget<'a> {
    pub connection: &'a str,
    pub gatt_session: &'a str,
    pub characteristic: &'a str,
}

/// One event on a live subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionEvent {
    Notification {
        characteristic: String,
        value: Vec<u8>,
    },
    Ended {
        reason: NotificationEndReason,
    },
}

async fn next_wire_frame(
    framed: &mut Framed<UnixStream, ClientCodec>,
    timeout: Duration,
) -> Result<ServerFrame, ClientError> {
    match tokio::time::timeout(timeout, framed.next()).await {
        Ok(Some(Ok(frame))) => Ok(frame),
        Ok(Some(Err(error))) => Err(ClientError::Protocol(error.to_string())),
        Ok(None) => Err(ClientError::Protocol(
            "the daemon closed the connection without answering".to_owned(),
        )),
        Err(_) => Err(ClientError::Timeout),
    }
}

async fn next_raw_frame(
    framed: &mut Framed<UnixStream, ClientCodec>,
    timeout: Duration,
) -> Result<ServerFrame, ClientError> {
    reject_error_frame(next_wire_frame(framed, timeout).await?)
}

impl Session {
    /// Open one lease and read the daemon's hello.
    pub async fn open(socket: &Path) -> Result<Self, ClientError> {
        let stream = UnixStream::connect(socket).await?;
        let mut framed = Framed::new(stream, ClientCodec::new());
        framed
            .send(ClientRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: None,
            })
            .await
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let frame = next_raw_frame(&mut framed, EXCHANGE_TIMEOUT).await?;
        let ServerFrame::Hello {
            client_id,
            contract_version,
            platform,
            adapter,
            scan,
            connections,
            ..
        } = frame
        else {
            return Err(ClientError::Protocol(format!(
                "expected hello from the daemon, got {frame:?}"
            )));
        };
        Ok(Self {
            framed,
            hello: HelloReport {
                client_id,
                contract_version,
                platform,
                adapter,
                scan_session: match scan {
                    ScanState::Idle => None,
                    ScanState::Active { session } => Some(session),
                },
                connections,
            },
        })
    }

    pub fn hello(&self) -> &HelloReport {
        &self.hello
    }

    pub async fn send(&mut self, request: ClientRequest) -> Result<(), ClientError> {
        self.framed
            .send(request)
            .await
            .map_err(|error| ClientError::Protocol(error.to_string()))
    }

    /// Next frame, bounded by `timeout`; `Error` frames become `ClientError::Daemon`.
    pub async fn next(&mut self, timeout: Duration) -> Result<ServerFrame, ClientError> {
        next_raw_frame(&mut self.framed, timeout).await
    }

    async fn next_unfiltered(&mut self, timeout: Duration) -> Result<ServerFrame, ClientError> {
        next_wire_frame(&mut self.framed, timeout).await
    }

    /// Send `request` and wait until `extract` maps the matching response, skipping unsolicited
    /// observations.
    pub async fn exchange<T>(
        &mut self,
        request: ClientRequest,
        timeout: Duration,
        mut extract: impl FnMut(ServerFrame) -> Result<Option<T>, ClientError>,
    ) -> Result<T, ClientError> {
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| ClientError::Protocol("timeout duration out of range".to_owned()))?;
        self.send(request).await?;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(ClientError::Timeout);
            }
            let frame = self.next(remaining).await?;
            match frame {
                ServerFrame::Adapter { .. }
                | ServerFrame::GattInvalidated { .. }
                | ServerFrame::Notification { .. }
                | ServerFrame::NotificationEnded { .. }
                | ServerFrame::Event { .. }
                | ServerFrame::ScanDone { .. }
                | ServerFrame::StopRequested { .. }
                | ServerFrame::ConnectionEnded { .. } => continue,
                other => {
                    let debug_name = format!("{other:?}");
                    if let Some(value) = extract(other)? {
                        return Ok(value);
                    }
                    return Err(ClientError::Protocol(format!(
                        "unexpected frame from the daemon: {debug_name}"
                    )));
                }
            }
        }
    }

    /// Leave the lease cleanly, awaiting the daemon's `Bye` (or EOF) briefly so the daemon
    /// does not observe an abrupt `EPIPE` write failure and retain the lease for the grace window.
    pub async fn close(mut self) {
        if self.send(ClientRequest::Quit).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                while let Some(frame) = self.framed.next().await {
                    match frame {
                        Ok(ServerFrame::Bye) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            })
            .await;
        }
    }
}

/// The daemon's own wording, plus the platform identity when the boundary quoted one.
///
/// The daemon's error frame carries these as separate fields (a front end renders them
/// separately); this one-shot client prints one line, so it composes the same suffix the
/// contract's own `Display` uses instead of dropping the platform's diagnosis.
fn with_platform(mut text: String, platform: Option<&PlatformErrorDetails>) -> String {
    if let Some(identity) = platform.and_then(PlatformErrorDetails::identity) {
        text.push_str(" [");
        text.push_str(&identity);
        text.push(']');
    }
    text
}

fn reject_error_frame(frame: ServerFrame) -> Result<ServerFrame, ClientError> {
    match frame {
        ServerFrame::Error {
            category, failure, ..
        } => Err(ClientError::Daemon(with_platform(
            format!("{}/{}: {}", category, failure.code, failure.message),
            failure.platform_details.as_ref(),
        ))),
        other => Ok(other),
    }
}

/// Resolve the peer the caller asked for: an explicit id, or a scan until a name matches.
pub async fn resolve_peer(
    session: &mut Session,
    selector: &PeerSelector,
) -> Result<String, ClientError> {
    if let Some(peripheral) = &selector.peripheral {
        return Ok(peripheral.clone());
    }
    let Some(needle) = selector.name.as_deref() else {
        return Err(ClientError::Protocol(
            "give --peripheral <id> or --name <substring>".to_owned(),
        ));
    };
    if needle.is_empty() || needle.len() > bleng_core::MAX_LOCAL_NAME_BYTES {
        return Err(ClientError::Protocol(format!(
            "peer name selector must be between 1 and {} bytes",
            bleng_core::MAX_LOCAL_NAME_BYTES
        )));
    }
    let needle = needle.to_lowercase();
    let max_scan = Duration::from_secs(86_400);
    if selector.scan_timeout.is_zero() || selector.scan_timeout > max_scan {
        return Err(ClientError::Protocol(format!(
            "scan timeout must be between 1s and {}s",
            max_scan.as_secs()
        )));
    }
    let deadline = tokio::time::Instant::now()
        .checked_add(selector.scan_timeout)
        .ok_or_else(|| ClientError::Protocol("scan timeout duration out of range".to_owned()))?;
    let millis = selector.scan_timeout.as_millis().min(u128::from(u64::MAX)) as u64;
    let mut owns_scan = true;
    let mut retried_after_watch = false;
    session.send(ClientRequest::scan(Some(millis))).await?;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(ClientError::Protocol(format!(
                "no advertisement matched {needle:?} within {}s",
                selector.scan_timeout.as_secs()
            )));
        }
        match session.next_unfiltered(remaining).await {
            Ok(frame) => match frame {
                ServerFrame::Event {
                    peripheral,
                    name: Some(name),
                    ..
                } if name.to_lowercase().contains(&needle) => {
                    if owns_scan {
                        session.send(ClientRequest::ScanStop).await?;
                        // Drain the scan's terminal within the daemon's 10s stop budget, or
                        // `StopRequested`/`ScanDone` arrive as unexpected frames at the next request.
                        let stop_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                        let mut stopped = false;
                        let mut done = false;
                        while !(stopped && done) {
                            let remaining = stop_deadline
                                .saturating_duration_since(tokio::time::Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            match session.next_unfiltered(remaining).await {
                                Ok(ServerFrame::StopRequested { .. }) => stopped = true,
                                Ok(ServerFrame::ScanDone { .. }) => done = true,
                                Ok(ServerFrame::Error {
                                    ref category,
                                    ref failure,
                                    ..
                                }) if *category == bleng_wire::ErrorCategory::Request
                                    && failure.message.contains("no active scan") =>
                                {
                                    // Benign race: the scan's own timer expired before ScanStop ran.
                                    stopped = true;
                                }
                                Ok(
                                    ServerFrame::Event { .. }
                                    | ServerFrame::Adapter { .. }
                                    | ServerFrame::GattInvalidated { .. },
                                ) => {}
                                Ok(other) => {
                                    let _ = reject_error_frame(other)?;
                                    break;
                                }
                                Err(ClientError::Timeout) => break,
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    return Ok(peripheral);
                }
                ServerFrame::Event { .. }
                | ServerFrame::Adapter { .. }
                | ServerFrame::GattInvalidated { .. }
                | ServerFrame::ScanStarted { .. }
                | ServerFrame::Watching { .. }
                | ServerFrame::StopRequested { .. } => {}
                // Another lease owns the scan: watch it instead of failing.
                ServerFrame::Busy { .. } => {
                    owns_scan = false;
                    session.send(ClientRequest::ScanWatch).await?;
                }
                ServerFrame::Error {
                    ref category,
                    ref failure,
                    ..
                } if !owns_scan
                    && !retried_after_watch
                    && *category == bleng_wire::ErrorCategory::Request
                    && failure.message.contains("no active scan") =>
                {
                    // The other client's scan ended between Busy and ScanWatch: start our own.
                    retried_after_watch = true;
                    owns_scan = true;
                    let remaining_ms = remaining.as_millis().clamp(1, u128::from(u64::MAX)) as u64;
                    session
                        .send(ClientRequest::scan(Some(remaining_ms)))
                        .await?;
                }
                ServerFrame::ScanDone { .. } => {
                    return Err(ClientError::Protocol(format!(
                        "the scan window ended before a peer matched {needle:?}; raise --scan-timeout"
                    )));
                }
                other => {
                    let other = reject_error_frame(other)?;
                    return Err(ClientError::Protocol(format!(
                        "unexpected frame while scanning: {other:?}"
                    )));
                }
            },
            // A silent window is "nothing matched", not "the daemon is gone": the scan has
            // its own deadline, and reporting a client timeout here would hide the reason.
            Err(ClientError::Timeout) => {
                return Err(ClientError::Protocol(format!(
                    "no advertisement matched {needle:?} within {}s",
                    selector.scan_timeout.as_secs()
                )));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Connect to one peripheral and return the daemon's connection id.
///
/// `auto_connect` asks for a standing link; a backend that cannot express it
/// answers with a typed error frame, which `expect` turns into a `ClientError`.
pub async fn connect_peer(
    session: &mut Session,
    peripheral: &str,
    auto_connect: bool,
    timeout: Duration,
) -> Result<String, ClientError> {
    let timeout_ms =
        auto_connect.then(|| timeout.as_millis().clamp(1, u128::from(u32::MAX)) as u32);
    // Give the daemon's own auto_connect deadline headroom so its typed error frame arrives
    // before the client-side exchange timeout fires.
    let exchange_timeout = if auto_connect {
        timeout.saturating_add(Duration::from_secs(5))
    } else {
        timeout
    };
    session
        .exchange(
            ClientRequest::Connect {
                request_id: None,
                peripheral: peripheral.to_owned(),
                auto_connect,
                timeout_ms,
            },
            exchange_timeout,
            |frame| match frame {
                ServerFrame::Connected { connection, .. } => Ok(Some(connection)),
                _ => Ok(None),
            },
        )
        .await
}

/// Discover the GATT database of one connection.
pub async fn discover_gatt(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<GattView, ClientError> {
    session
        .exchange(
            ClientRequest::DiscoverGatt {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::Gatt {
                    session: gatt_session,
                    services,
                    ..
                } => Ok(Some(GattView {
                    session: gatt_session,
                    services,
                })),
                _ => Ok(None),
            },
        )
        .await
}

/// Find one characteristic by UUID (16-bit short form or full text), optionally
/// scoped to a service. Ambiguity is an error that lists the candidate services.
pub fn find_characteristic<'a>(
    services: &'a [GattService],
    uuid: &str,
    service: Option<&str>,
) -> Result<(String, &'a GattCharacteristic), String> {
    let wanted = normalize_uuid(uuid);
    let service_wanted = service.map(normalize_uuid);
    let mut matches = services
        .iter()
        .filter(|candidate| match &service_wanted {
            Some(wanted_service) => uuid_eq(wanted_service, &normalize_uuid(&candidate.uuid.value)),
            None => true,
        })
        .flat_map(|candidate| {
            candidate
                .characteristics
                .iter()
                .filter(|characteristic| {
                    uuid_eq(&wanted, &normalize_uuid(&characteristic.uuid.value))
                })
                .map(move |characteristic| (candidate, characteristic))
        })
        .collect::<Vec<_>>();
    match matches.len() {
        0 => Err(format!(
            "no characteristic {uuid} in the discovered database"
        )),
        1 => {
            let (_, characteristic) = matches.remove(0);
            Ok((characteristic.id.value.to_string(), characteristic))
        }
        _ => Err(format!(
            "characteristic {uuid} is ambiguous; scope it with --service ({})",
            matches
                .iter()
                .map(|(service, _)| service.uuid.value.clone())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn normalize_uuid(uuid: &str) -> String {
    uuid.chars()
        .filter(|character| *character != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_short_uuid(value: &str) -> bool {
    matches!(value.len(), 4 | 8) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn canonical_hex(uuid: &str) -> Option<String> {
    bleng_core::BluetoothUuid::canonicalize(uuid).map(|canonical| normalize_uuid(&canonical.value))
}

fn is_bluetooth_base_uuid(normalized: &str) -> bool {
    normalized.len() == 32 && normalized.ends_with("00001000800000805f9b34fb")
}

fn matches_short_against_full(short: &str, full: &str) -> bool {
    if !is_short_uuid(short) || full.len() != 32 {
        return false;
    }
    if canonical_hex(short).as_deref() == Some(full) {
        return true;
    }
    // For Bluetooth SIG base UUIDs (`0000XXXX-0000-1000-8000-00805f9b34fb`), never fall back to
    // raw prefix matching so `"0000"` cannot match every standard service and `"180d"` cannot
    // match an unrelated 32-bit SIG UUID. Custom 128-bit UUIDs still accept a 4- or 8-hex-digit
    // leading prefix (e.g. `fff3` or `fff30000` for `fff30000-0000-4000-8000-000000000000`).
    !is_bluetooth_base_uuid(full) && full.starts_with(short)
}

fn uuid_eq(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    matches_short_against_full(left, right) || matches_short_against_full(right, left)
}

/// Disconnect one connection and wait for the daemon's confirmation.
pub async fn disconnect_peer(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<(), ClientError> {
    session
        .exchange(
            ClientRequest::Disconnect {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| Ok(matches!(frame, ServerFrame::Disconnected { .. }).then_some(())),
        )
        .await
}

/// Ask the backend for one device inventory; `companion` may be a typed refusal.
pub async fn query_devices(
    session: &mut Session,
    kind: DeviceQueryKind,
    services: Vec<String>,
    timeout: Duration,
) -> Result<(DeviceQueryKind, Vec<DeviceRecord>), ClientError> {
    session
        .exchange(
            ClientRequest::QueryDevices { kind, services },
            timeout,
            |frame| match frame {
                ServerFrame::Devices { kind, devices } => Ok(Some((kind, devices))),
                _ => Ok(None),
            },
        )
        .await
}

/// Read one characteristic; returns the decoded bytes.
pub async fn read_characteristic(
    session: &mut Session,
    target: CharacteristicTarget<'_>,
    timeout: Duration,
) -> Result<Vec<u8>, ClientError> {
    session
        .exchange(
            ClientRequest::ReadCharacteristic {
                connection: target.connection.to_owned(),
                session: target.gatt_session.to_owned(),
                characteristic: target.characteristic.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::Read { value, .. } => decode_value(&value).map(Some),
                _ => Ok(None),
            },
        )
        .await
}

/// Write one characteristic from raw bytes.
pub async fn write_characteristic(
    session: &mut Session,
    target: CharacteristicTarget<'_>,
    value: &[u8],
    write_type: WriteType,
    timeout: Duration,
) -> Result<(), ClientError> {
    session
        .exchange(
            ClientRequest::WriteCharacteristic {
                connection: target.connection.to_owned(),
                session: target.gatt_session.to_owned(),
                characteristic: target.characteristic.to_owned(),
                value: base64_encode(value),
                write_type,
            },
            timeout,
            |frame| Ok(matches!(frame, ServerFrame::Written { .. }).then_some(())),
        )
        .await
}

/// Subscribe and return the daemon's subscription id.
pub async fn subscribe(
    session: &mut Session,
    target: CharacteristicTarget<'_>,
    mode: NotificationModeRequest,
    timeout: Duration,
) -> Result<String, ClientError> {
    session
        .exchange(
            ClientRequest::Subscribe {
                connection: target.connection.to_owned(),
                session: target.gatt_session.to_owned(),
                characteristic: target.characteristic.to_owned(),
                mode,
            },
            timeout,
            |frame| match frame {
                ServerFrame::Subscribed { subscription, .. } => Ok(Some(subscription)),
                _ => Ok(None),
            },
        )
        .await
}

/// Next event on a subscription; `Ended` is reported, not swallowed.
pub async fn next_subscription_event(
    session: &mut Session,
    timeout: Duration,
) -> Result<SubscriptionEvent, ClientError> {
    let deadline = tokio::time::Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| ClientError::Protocol("timeout duration out of range".to_owned()))?;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(ClientError::Timeout);
        }
        match session.next(remaining).await? {
            ServerFrame::Adapter { .. }
            | ServerFrame::GattInvalidated { .. }
            | ServerFrame::Event { .. }
            | ServerFrame::ScanDone { .. }
            | ServerFrame::StopRequested { .. }
            | ServerFrame::ConnectionEnded { .. } => continue,
            ServerFrame::Notification {
                characteristic,
                value,
                ..
            } => {
                return Ok(SubscriptionEvent::Notification {
                    characteristic,
                    value: decode_value(&value)?,
                });
            }
            ServerFrame::NotificationEnded { reason, .. } => {
                return Ok(SubscriptionEvent::Ended { reason });
            }
            other => {
                return Err(ClientError::Protocol(format!(
                    "unexpected frame on a subscription: {other:?}"
                )));
            }
        }
    }
}

/// Best-effort unsubscribe before the lease ends.
pub async fn unsubscribe(
    session: &mut Session,
    connection: &str,
    gatt_session: &str,
    subscription: &str,
    timeout: Duration,
) -> Result<(), ClientError> {
    session
        .exchange(
            ClientRequest::Unsubscribe {
                connection: connection.to_owned(),
                session: gatt_session.to_owned(),
                subscription: subscription.to_owned(),
            },
            timeout,
            |frame| Ok(matches!(frame, ServerFrame::Unsubscribed { .. }).then_some(())),
        )
        .await
}

fn decode_value(value: &str) -> Result<Vec<u8>, ClientError> {
    base64_decode(value).ok_or_else(|| {
        ClientError::Protocol(format!(
            "the daemon sent a value that is not base64: {value}"
        ))
    })
}

/// Find one descriptor of one characteristic by UUID (short or full form).
pub fn find_descriptor(characteristic: &GattCharacteristic, uuid: &str) -> Result<String, String> {
    let wanted = normalize_uuid(uuid);
    let mut matches = characteristic
        .descriptors
        .iter()
        .filter(|descriptor| uuid_eq(&wanted, &normalize_uuid(&descriptor.uuid.value)));
    let Some(descriptor) = matches.next() else {
        return Err(format!(
            "no descriptor {uuid} on characteristic {}",
            characteristic.uuid.value
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "descriptor {uuid} is ambiguous on characteristic {}",
            characteristic.uuid.value
        ));
    }
    Ok(descriptor.id.value.to_string())
}

/// Read one descriptor; returns the decoded bytes.
pub async fn read_descriptor(
    session: &mut Session,
    target: CharacteristicTarget<'_>,
    descriptor: &str,
    timeout: Duration,
) -> Result<Vec<u8>, ClientError> {
    session
        .exchange(
            ClientRequest::ReadDescriptor {
                connection: target.connection.to_owned(),
                session: target.gatt_session.to_owned(),
                characteristic: target.characteristic.to_owned(),
                descriptor: descriptor.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::DescriptorRead { value, .. } => decode_value(&value).map(Some),
                _ => Ok(None),
            },
        )
        .await
}

/// Write one descriptor from raw bytes.
pub async fn write_descriptor(
    session: &mut Session,
    target: CharacteristicTarget<'_>,
    descriptor: &str,
    value: &[u8],
    timeout: Duration,
) -> Result<(), ClientError> {
    session
        .exchange(
            ClientRequest::WriteDescriptor {
                connection: target.connection.to_owned(),
                session: target.gatt_session.to_owned(),
                characteristic: target.characteristic.to_owned(),
                descriptor: descriptor.to_owned(),
                value: base64_encode(value),
            },
            timeout,
            |frame| Ok(matches!(frame, ServerFrame::DescriptorWritten { .. }).then_some(())),
        )
        .await
}

/// Read the connected RSSI of one link.
pub async fn read_rssi(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<i16, ClientError> {
    session
        .exchange(
            ClientRequest::ReadRssi {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::Rssi { rssi, .. } => Ok(Some(rssi)),
                _ => Ok(None),
            },
        )
        .await
}

/// Ask the platform for the current link's MTU facts.
pub async fn query_mtu(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<MtuInfo, ClientError> {
    session
        .exchange(
            ClientRequest::QueryMtu {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::Mtu { info, .. } => Ok(Some(info)),
                _ => Ok(None),
            },
        )
        .await
}

/// Request a larger MTU; the answer is the platform's resulting view, not a promise.
pub async fn request_mtu(
    session: &mut Session,
    connection: &str,
    mtu: u16,
    timeout: Duration,
) -> Result<MtuInfo, ClientError> {
    session
        .exchange(
            ClientRequest::RequestMtu {
                connection: connection.to_owned(),
                mtu,
            },
            timeout,
            |frame| match frame {
                ServerFrame::Mtu { info, .. } => Ok(Some(info)),
                _ => Ok(None),
            },
        )
        .await
}

/// Ask the platform for the active TX/RX PHY on this connection.
pub async fn query_phy(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<PhyInfo, ClientError> {
    session
        .exchange(
            ClientRequest::QueryPhy {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::Phy { info, .. } => Ok(Some(info)),
                _ => Ok(None),
            },
        )
        .await
}

/// Request a preferred TX/RX PHY; the answer is the resulting active PHY, never an echo.
pub async fn request_phy(
    session: &mut Session,
    connection: &str,
    preference: PhyPreference,
    timeout: Duration,
) -> Result<PhyInfo, ClientError> {
    session
        .exchange(
            ClientRequest::RequestPhy {
                connection: connection.to_owned(),
                preference,
            },
            timeout,
            |frame| match frame {
                ServerFrame::Phy { info, .. } => Ok(Some(info)),
                _ => Ok(None),
            },
        )
        .await
}

/// Ask for a connection priority; returns the label the daemon accepted.
pub async fn set_connection_priority(
    session: &mut Session,
    connection: &str,
    priority: ConnectionPriority,
    timeout: Duration,
) -> Result<ConnectionPriority, ClientError> {
    session
        .exchange(
            ClientRequest::SetConnectionPriority {
                connection: connection.to_owned(),
                priority,
            },
            timeout,
            |frame| match frame {
                ServerFrame::PrioritySet { priority, .. } => Ok(Some(priority)),
                _ => Ok(None),
            },
        )
        .await
}

/// Ask the platform to drop its cached GATT database for this link.
pub async fn refresh_gatt_cache(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<(), ClientError> {
    session
        .exchange(
            ClientRequest::RefreshGattCache {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| Ok(matches!(frame, ServerFrame::GattCacheRefreshed { .. }).then_some(())),
        )
        .await
}

/// Create a bond; the terminal `BondState` is the platform's report.
pub async fn create_bond(
    session: &mut Session,
    connection: &str,
    pin: Option<&str>,
    timeout: Duration,
) -> Result<BondState, ClientError> {
    session
        .exchange(
            ClientRequest::CreateBond {
                connection: connection.to_owned(),
                pin: pin.map(str::to_owned),
                timeout_ms: None,
            },
            timeout,
            |frame| match frame {
                ServerFrame::BondState { state, .. } => Ok(Some(state)),
                _ => Ok(None),
            },
        )
        .await
}

/// Remove a bond; the terminal `BondState` is the platform's report.
pub async fn remove_bond(
    session: &mut Session,
    connection: &str,
    timeout: Duration,
) -> Result<BondState, ClientError> {
    session
        .exchange(
            ClientRequest::RemoveBond {
                connection: connection.to_owned(),
            },
            timeout,
            |frame| match frame {
                ServerFrame::BondState { state, .. } => Ok(Some(state)),
                _ => Ok(None),
            },
        )
        .await
}
