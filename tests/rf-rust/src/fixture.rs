//! Unified single-protocol Rust client for driving `nrfix gatt` (canonical full-duplex COBS + CRC-32).
//!
//! Strictly mirrors `nrfix/crates/nrfix/src/session.rs` (`SessionCommand` / `OutEvent`).
//! Every target identity, profile JSON, and timing bound comes from explicit environment variables
//! (zero hardcoded UUIDs, names, handles, or serials); characteristic roles (`"read-write"`,
//! `"updates"`, `"indications"`, `"read-only"`, `"write-only"`, `"description"`) are resolved
//! automatically by `nrfix` from the board's live `Hello.handles`.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::profile::{FixtureProfile, ProfileError};

const DEFAULT_LEASE_SECONDS: u16 = 120;

#[derive(Debug, Error)]
pub enum FixtureError {
    #[error("missing required hardware environment variable: {0}")]
    MissingEnv(String),
    #[error("invalid environment value for {key}: {value}")]
    InvalidEnv { key: String, value: String },
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    #[error("failed to spawn nrfix process: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("fixture I/O failure: {0}")]
    Io(#[source] std::io::Error),
    #[error("invalid fixture JSON event: {0}")]
    Json(#[from] serde_json::Error),
    #[error("fixture event timed out after {0:?}")]
    Timeout(Duration),
    #[error("fixture process exited with non-zero status: {0}")]
    NonZeroExit(i32),
    #[error("fixture protocol violation: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, FixtureError>;

/// Deterministic burst payload generator matching `nrfix_board::controller::BurstState::fill_payload`.
pub fn expected_burst_payload(index: u16, payload_len: u8, seed: u32) -> Vec<u8> {
    let len = usize::from(payload_len);
    let mut out = vec![0u8; len];
    if len >= 2 {
        out[0..2].copy_from_slice(&index.to_le_bytes());
    }
    let mut x = seed ^ (u32::from(index).wrapping_mul(0x9E37_79B9));
    for byte in out.iter_mut().skip(2) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *byte = (x & 0xFF) as u8;
    }
    out
}

/// Explicit hardware target inputs for one pinned `nrfix` DK owner plus its frozen [`FixtureProfile`].
#[derive(Debug, Clone)]
pub struct NrfixTargetSpec {
    pub cli: PathBuf,
    pub manifest: PathBuf,
    pub manifest_pin: String,
    pub profile_json: PathBuf,
    pub profile: FixtureProfile,
    pub port: String,
    pub probe_serial: String,
    pub lease_seconds: u16,
}

fn strip_toml_comment(raw_line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in raw_line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else if ch == '"' {
            in_double = true;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '#' {
            return &raw_line[..idx];
        }
    }
    raw_line
}

fn parse_toml_string(raw_val: &str) -> Option<String> {
    let v = raw_val.trim();
    if v.len() < 2 {
        return None;
    }
    if v.starts_with('\'') && v.ends_with('\'') {
        let inner = &v[1..v.len() - 1];
        return (!inner.trim().is_empty()).then(|| inner.trim().to_owned());
    }
    if v.starts_with('"') && v.ends_with('"') {
        // Basic TOML double-quoted string unescaping for standard escapes.
        let mut out = String::with_capacity(v.len() - 2);
        let mut chars = v[1..v.len() - 1].chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(ch);
            }
        }
        return (!out.trim().is_empty()).then(|| out.trim().to_owned());
    }
    None
}

/// Parse `[peripheral_nrf52840.devices.<slot>]` (`port`, `probe_serial`, `profile`) from
/// `blengine.local.toml` without adding external TOML parser dependencies.
pub fn parse_local_toml_device(
    toml_text: &str,
    slot_table: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let target_header = format!("[peripheral_nrf52840.devices.{slot_table}]");
    let mut in_section = false;
    let mut port = None;
    let mut probe_serial = None;
    let mut profile = None;
    for raw_line in toml_text.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == target_header;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, raw_val)) = line.split_once('=') {
            let k = key.trim();
            if let Some(unquoted) = parse_toml_string(raw_val) {
                match k {
                    "port" => port = Some(unquoted),
                    "probe_serial" => probe_serial = Some(unquoted),
                    "profile" => profile = Some(unquoted),
                    _ => {}
                }
            }
        }
    }
    (port, probe_serial, profile)
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl NrfixTargetSpec {
    /// Load primary DK target from `BLENG_RF_*` env vars, falling back to `blengine.local.toml` (`dk_a`).
    pub fn from_env() -> Result<Self> {
        Self::from_env_prefix_with_slot("BLENG_RF", "dk_a")
    }

    /// Load secondary DK target from `BLENG_RF_B_*` env vars, falling back to `blengine.local.toml` (`dk_b`).
    pub fn from_env_secondary() -> Result<Self> {
        Self::from_env_prefix_with_slot("BLENG_RF_B", "dk_b")
    }

    pub fn from_env_prefix(prefix: &str) -> Result<Self> {
        let slot = if prefix == "BLENG_RF_B" {
            "dk_b"
        } else {
            "dk_a"
        };
        Self::from_env_prefix_with_slot(prefix, slot)
    }

    fn from_env_prefix_with_slot(prefix: &str, slot_table: &str) -> Result<Self> {
        let root = workspace_root();
        let (cfg_port, cfg_serial, cfg_profile) =
            std::fs::read_to_string(root.join("blengine.local.toml"))
                .map(|text| parse_local_toml_device(&text, slot_table))
                .unwrap_or((None, None, None));

        let env_opt = |suffix: &str| {
            let key = format!("{prefix}_{suffix}");
            std::env::var(&key).ok().filter(|v| !v.trim().is_empty())
        };
        let req = |suffix: &str| {
            env_opt(suffix).ok_or_else(|| FixtureError::MissingEnv(format!("{prefix}_{suffix}")))
        };
        let req_or_shared = |suffix: &str| {
            req(suffix).or_else(|_| {
                let shared = format!("BLENG_RF_{suffix}");
                std::env::var(&shared)
                    .ok()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| FixtureError::MissingEnv(format!("{prefix}_{suffix}")))
            })
        };

        let lease_key = format!("{prefix}_LEASE_SECS");
        let lease_seconds =
            match std::env::var(&lease_key).or_else(|_| std::env::var("BLENG_RF_LEASE_SECS")) {
                Ok(raw) if !raw.trim().is_empty() => {
                    let parsed: u16 = raw.trim().parse().map_err(|_| FixtureError::InvalidEnv {
                        key: lease_key.clone(),
                        value: raw.clone(),
                    })?;
                    if parsed == 0 {
                        return Err(FixtureError::InvalidEnv {
                            key: lease_key,
                            value: raw,
                        });
                    }
                    parsed
                }
                _ => DEFAULT_LEASE_SECONDS,
            };

        let profile_raw = env_opt("PROFILE_JSON")
            .or(cfg_profile)
            .ok_or_else(|| FixtureError::MissingEnv(format!("{prefix}_PROFILE_JSON")))?;
        let profile_candidate = PathBuf::from(&profile_raw);
        let profile_json = if profile_candidate.is_absolute() {
            profile_candidate
        } else {
            root.join(profile_candidate)
        };
        let profile = FixtureProfile::load(&profile_json)?;

        let port = env_opt("PORT")
            .or(cfg_port)
            .ok_or_else(|| FixtureError::MissingEnv(format!("{prefix}_PORT")))?;
        let probe_serial = env_opt("PROBE_SERIAL")
            .or(cfg_serial)
            .ok_or_else(|| FixtureError::MissingEnv(format!("{prefix}_PROBE_SERIAL")))?;

        Ok(Self {
            cli: PathBuf::from(req_or_shared("NRFIX_CLI")?),
            manifest: PathBuf::from(req("MANIFEST")?),
            manifest_pin: req("MANIFEST_PIN")?,
            profile_json,
            profile,
            port,
            probe_serial,
            lease_seconds,
        })
    }
}

/// Optional ATT error code override from `BLENG_RF_ATT_ERROR_CODE` (decimal or `0x` hex).
pub fn configured_att_error_code(default_code: u8) -> u8 {
    let Ok(raw) = std::env::var("BLENG_RF_ATT_ERROR_CODE") else {
        return default_code;
    };
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u8::from_str_radix(hex, 16).unwrap_or(default_code)
    } else {
        trimmed.parse::<u8>().unwrap_or(default_code)
    }
}

/// Optional cycle count for repeated-recovery scenes (`BLENG_RF_RECOVERY_CYCLES`, default `3`).
pub fn configured_recovery_cycles(default_cycles: usize) -> usize {
    std::env::var("BLENG_RF_RECOVERY_CYCLES")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(default_cycles)
}

/// Canonical NDJSON commands accepted by `nrfix gatt` on stdin (`nrfix/crates/nrfix/src/session.rs`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum FixtureCommand {
    Ping {
        nonce: u32,
    },
    QueryState,
    RenewLease {
        lease_seconds: u16,
    },
    UpdateAdvertising {
        local_name: String,
        mfg_company_id: u16,
        mfg_payload_hex: String,
        connectable: bool,
        tx_power_dbm: i8,
    },
    ArmFault {
        conn_id: u8,
        seq: u32,
        operation: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        handle: Option<u16>,
        decision: String,
        att_error_code: u8,
        delay_ms: u16,
        disconnect_on_capture: bool,
        hold_ms: u16,
    },
    ResolveFault {
        conn_id: u8,
        seq: u32,
        decision: String,
        att_error_code: u8,
    },
    AbortFault {
        conn_id: u8,
        seq: u32,
    },
    Publish {
        conn_id: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        handle: Option<u16>,
        mode: String,
        value_hex: String,
    },
    StartBurst {
        conn_id: u8,
        burst_id: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        handle: Option<u16>,
        mode: String,
        count: u16,
        interval_ms: u16,
        payload_len: u8,
        progress_every: u16,
        seed: u32,
    },
    StopBurst {
        conn_id: u8,
        burst_id: u16,
    },
    MutateGatt {
        mutation: String,
        service_uuid_hex: String,
        service_changed_handle: u16,
    },
    ConfigureLink {
        preferred_rx_mtu: u16,
        preferred_phy: String,
        conn_interval_min_1250us: u16,
        conn_interval_max_1250us: u16,
    },
    ConfigureSecurity {
        mode: String,
        passkey: u32,
    },
    EndLink {
        conn_id: u8,
        reason: u8,
    },
    Finish {},
}

/// Canonical NDJSON events emitted by `nrfix gatt` on stdout (`nrfix/crates/nrfix/src/session.rs`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum FixtureEvent {
    Advertising {
        generation: u32,
        database_epoch: u32,
    },
    Pong {
        nonce: u32,
        timestamp_us: u64,
    },
    State {
        generation: u32,
        database_epoch: u32,
        mode: u8,
        active_connections: u8,
        active_fault_rules: u8,
        active_burst_id: u16,
        disconnects: u32,
        resyncs: u32,
    },
    Ack {
        op: String,
    },
    BurstStarted {
        burst_id: u16,
        count: u16,
    },
    GattMutated {
        database_epoch: u32,
        service_count: u8,
    },
    PeerConnected {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        peer_hex: String,
        mtu: u16,
        conn_interval_1250us: u16,
    },
    PeerDisconnected {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        peer_hex: String,
        reason: u8,
    },
    LinkUpdated {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        mtu: u16,
        conn_interval_1250us: u16,
        #[serde(default)]
        tx_phy: String,
        #[serde(default)]
        rx_phy: String,
    },
    FaultHeld {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        seq: u32,
        #[serde(default)]
        operation: String,
        handle: u16,
        value_len: u16,
    },
    FaultCompleted {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        seq: u32,
        outcome: u8,
        #[serde(default)]
        decision: String,
        att_code: u8,
    },
    PublicationProgressed {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        handle: u16,
        stage: u8,
        database_epoch: u32,
    },
    BurstProgress {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        burst_id: u16,
        sent: u16,
        confirmed: u16,
        failed: u16,
        finished: bool,
    },
    GattChanged {
        timestamp_us: u64,
        database_epoch: u32,
        #[serde(default)]
        mutation: String,
        service_uuid_hex: String,
    },
    CccdChanged {
        timestamp_us: u64,
        conn_id: u8,
        generation: u32,
        handle: u16,
        value: u16,
    },
    AdvertisingUpdated {
        timestamp_us: u64,
        generation: u32,
        connectable: bool,
        tx_power_dbm: i8,
    },
    FrameResynced {
        timestamp_us: u64,
        dropped_bytes: u32,
    },
    Finished,
}

const MAX_QUEUED_EVENTS: usize = 4096;
const MAX_PENDING_EVENTS: usize = 4096;
const MAX_LINE_BYTES: u64 = 16 * 1024;

/// Live single-protocol `nrfix gatt` child owner. Overflow invalidates the entire session,
/// but the reader must still drain the pipe while the owner waits for the child to exit.
pub struct NrfixOwner {
    child: Child,
    stdin: Option<ChildStdin>,
    lines_rx: mpsc::Receiver<io::Result<String>>,
    overflow: Arc<OnceLock<&'static str>>,
    reader_thread: Option<JoinHandle<()>>,
    pending_events: VecDeque<FixtureEvent>,
    event_timeout: Duration,
}

impl NrfixOwner {
    pub fn spawn(spec: &NrfixTargetSpec) -> Result<Self> {
        let child = Command::new(&spec.cli)
            .args([
                "gatt",
                "--port",
                &spec.port,
                "--probe-serial",
                &spec.probe_serial,
                "--manifest",
                &spec.manifest.to_string_lossy(),
                "--pin",
                &spec.manifest_pin,
                "--seconds",
                &spec.lease_seconds.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(FixtureError::Spawn)?;

        Self::from_child(child, Duration::from_secs(u64::from(spec.lease_seconds)))
    }

    pub(crate) fn from_child(mut child: Child, event_timeout: Duration) -> Result<Self> {
        let stdin = child.stdin.take().ok_or_else(|| {
            FixtureError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "missing child stdin",
            ))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            FixtureError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "missing child stdout",
            ))
        })?;
        let (lines_tx, lines_rx) = mpsc::sync_channel(MAX_QUEUED_EVENTS);
        let overflow = Arc::new(OnceLock::new());
        let reader_overflow = Arc::clone(&overflow);
        let reader_thread = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                let item = match reader
                    .by_ref()
                    .take(MAX_LINE_BYTES + 1)
                    .read_line(&mut line)
                {
                    Ok(0) => return,
                    Ok(n) if n as u64 > MAX_LINE_BYTES => {
                        let _ = reader_overflow.set("fixture stdout line overflow");
                        break;
                    }
                    Ok(_) => Ok(line),
                    Err(err) => Err(err),
                };
                let failed = item.is_err();
                if lines_tx.try_send(item).is_err() {
                    let _ = reader_overflow.set("fixture reader queue overflow");
                    break;
                }
                if failed {
                    break;
                }
            }
            // An error sent through a full channel could be lost. Wake any receiver before
            // draining the rest without allocating or waiting for a consumer (including Drop).
            drop(lines_tx);
            let _ = io::copy(&mut reader, &mut io::sink());
        });
        Ok(Self {
            child,
            stdin: Some(stdin),
            lines_rx,
            overflow,
            reader_thread: Some(reader_thread),
            pending_events: VecDeque::new(),
            event_timeout,
        })
    }

    /// Override the default per-event timeout used by `next_event` and `wait_for`.
    pub fn set_event_timeout(&mut self, timeout: Duration) {
        self.event_timeout = timeout;
    }

    fn check_overflow(&self) -> Result<()> {
        if let Some(message) = self.overflow.get() {
            return Err(FixtureError::Protocol((*message).to_owned()));
        }
        Ok(())
    }

    fn buffer_unmatched(&mut self, event: FixtureEvent) -> Result<()> {
        if self.pending_events.len() >= MAX_PENDING_EVENTS {
            let _ = self.overflow.set("fixture unmatched event queue overflow");
            return self.check_overflow();
        }
        self.pending_events.push_back(event);
        Ok(())
    }

    pub fn send(&mut self, cmd: &FixtureCommand) -> Result<()> {
        self.check_overflow()?;
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            FixtureError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "fixture stdin already closed",
            ))
        })?;
        let mut line = serde_json::to_string(cmd)?;
        line.push('\n');
        stdin.write_all(line.as_bytes()).map_err(FixtureError::Io)?;
        stdin.flush().map_err(FixtureError::Io)
    }

    fn read_line_timeout(&mut self, timeout: Duration) -> Result<Option<String>> {
        self.check_overflow()?;
        let received = self.lines_rx.recv_timeout(timeout);
        self.check_overflow()?;
        match received {
            Ok(Ok(line)) => Ok(Some(line)),
            Ok(Err(err)) => Err(FixtureError::Io(err)),
            Err(RecvTimeoutError::Disconnected) => Ok(None),
            Err(RecvTimeoutError::Timeout) => Err(FixtureError::Timeout(timeout)),
        }
    }

    fn read_wire_event_timeout(&mut self, timeout: Duration) -> Result<FixtureEvent> {
        let Some(line) = self.read_line_timeout(timeout)? else {
            return Err(FixtureError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "nrfix gatt closed stdout",
            )));
        };
        Ok(serde_json::from_str(line.trim())?)
    }

    pub fn next_event_timeout(&mut self, timeout: Duration) -> Result<FixtureEvent> {
        self.check_overflow()?;
        if let Some(evt) = self.pending_events.pop_front() {
            return Ok(evt);
        }
        self.read_wire_event_timeout(timeout)
    }

    pub fn next_event(&mut self) -> Result<FixtureEvent> {
        self.next_event_timeout(self.event_timeout)
    }

    pub fn wait_for_timeout(
        &mut self,
        timeout: Duration,
        mut predicate: impl FnMut(&FixtureEvent) -> bool,
    ) -> Result<FixtureEvent> {
        self.check_overflow()?;
        if let Some(pos) = self.pending_events.iter().position(&mut predicate) {
            return Ok(self
                .pending_events
                .remove(pos)
                .expect("index came from pending_events"));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FixtureError::Timeout(timeout));
            }
            let evt = self.read_wire_event_timeout(remaining)?;
            if predicate(&evt) {
                return Ok(evt);
            }
            self.buffer_unmatched(evt)?;
        }
    }

    pub fn wait_for(
        &mut self,
        predicate: impl FnMut(&FixtureEvent) -> bool,
    ) -> Result<FixtureEvent> {
        self.wait_for_timeout(self.event_timeout, predicate)
    }

    /// Move any already-received wire events into `pending_events` before sending a new command so
    /// stale unread `Ack` events from earlier fire-and-forget `send()` calls can never be mistaken
    /// for the reply to the command about to be sent.
    fn drain_unread_into_pending(&mut self) -> Result<()> {
        loop {
            self.check_overflow()?;
            match self.lines_rx.try_recv() {
                Ok(Ok(line)) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let evt: FixtureEvent = serde_json::from_str(trimmed)?;
                        self.buffer_unmatched(evt)?;
                    }
                }
                Ok(Err(err)) => return Err(FixtureError::Io(err)),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    fn wait_fresh_timeout(
        &mut self,
        timeout: Duration,
        mut predicate: impl FnMut(&FixtureEvent) -> bool,
    ) -> Result<FixtureEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FixtureError::Timeout(timeout));
            }
            let evt = self.read_wire_event_timeout(remaining)?;
            if predicate(&evt) {
                return Ok(evt);
            }
            if matches!(evt, FixtureEvent::Finished) {
                return Err(FixtureError::Protocol(
                    "fixture finished before expected reply arrived".to_owned(),
                ));
            }
            self.buffer_unmatched(evt)?;
        }
    }

    pub fn send_and_ack(&mut self, cmd: &FixtureCommand, expected_op: &str) -> Result<()> {
        self.drain_unread_into_pending()?;
        self.send(cmd)?;
        self.wait_fresh_timeout(
            self.event_timeout,
            |e| matches!(e, FixtureEvent::Ack { op } if op == expected_op),
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arm_fault_and_ack(
        &mut self,
        conn_id: u8,
        seq: u32,
        operation: &str,
        role: &str,
        decision: &str,
        att_error_code: u8,
        hold_ms: u16,
        disconnect_on_capture: bool,
    ) -> Result<()> {
        self.send_and_ack(
            &FixtureCommand::ArmFault {
                conn_id,
                seq,
                operation: operation.to_owned(),
                role: Some(role.to_owned()),
                handle: None,
                decision: decision.to_owned(),
                att_error_code,
                delay_ms: 0,
                disconnect_on_capture,
                hold_ms,
            },
            "arm-fault",
        )
    }

    pub fn wait_advertising(&mut self) -> Result<()> {
        self.wait_for(|e| matches!(e, FixtureEvent::Advertising { .. }))?;
        Ok(())
    }

    pub fn wait_connected(&mut self) -> Result<u8> {
        match self.wait_for(|e| matches!(e, FixtureEvent::PeerConnected { .. }))? {
            FixtureEvent::PeerConnected { conn_id, .. } => Ok(conn_id),
            _ => unreachable!(),
        }
    }

    pub fn wait_disconnected(&mut self) -> Result<u8> {
        match self.wait_for(|e| matches!(e, FixtureEvent::PeerDisconnected { .. }))? {
            FixtureEvent::PeerDisconnected { reason, .. } => Ok(reason),
            _ => unreachable!(),
        }
    }

    pub fn wait_fault_held(&mut self, expected_seq: u32) -> Result<u16> {
        match self.wait_for(
            |e| matches!(e, FixtureEvent::FaultHeld { seq, .. } if *seq == expected_seq),
        )? {
            FixtureEvent::FaultHeld { handle, .. } => Ok(handle),
            _ => unreachable!(),
        }
    }

    pub fn wait_fault_completed(&mut self, expected_seq: u32) -> Result<(u8, u8)> {
        match self.wait_for(
            |e| matches!(e, FixtureEvent::FaultCompleted { seq, .. } if *seq == expected_seq),
        )? {
            FixtureEvent::FaultCompleted {
                outcome, att_code, ..
            } => Ok((outcome, att_code)),
            _ => unreachable!(),
        }
    }

    pub fn finish(mut self) -> Result<serde_json::Value> {
        self.send(&FixtureCommand::Finish {})?;
        let _ = self.stdin.take();
        let deadline = Instant::now() + self.event_timeout;
        let mut saw_finished = self
            .pending_events
            .iter()
            .any(|evt| matches!(evt, FixtureEvent::Finished));
        let mut summary: Option<serde_json::Value> = None;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FixtureError::Timeout(self.event_timeout));
            }
            match self.read_line_timeout(remaining)? {
                Some(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if !saw_finished {
                        let event: FixtureEvent = serde_json::from_str(trimmed)?;
                        if matches!(event, FixtureEvent::Finished) {
                            saw_finished = true;
                        }
                    } else {
                        let doc: serde_json::Value = serde_json::from_str(trimmed)?;
                        if doc.get("event").is_some() {
                            let _: FixtureEvent = serde_json::from_value(doc)?;
                        } else if summary.is_some() {
                            return Err(FixtureError::Protocol(
                                "duplicate closing WireInspection summary".to_owned(),
                            ));
                        } else {
                            summary = Some(doc);
                        }
                    }
                }
                None => break,
            }
        }
        if let Some(handle) = self.reader_thread.take() {
            handle
                .join()
                .map_err(|_| FixtureError::Protocol("fixture reader panicked".to_owned()))?;
        }
        self.check_overflow()?;
        let status = self.child.wait().map_err(FixtureError::Io)?;
        if !status.success() {
            return Err(FixtureError::NonZeroExit(status.code().unwrap_or(-1)));
        }
        if !saw_finished {
            return Err(FixtureError::Protocol(
                "nrfix gatt exited without emitting finished event".to_owned(),
            ));
        }
        let summary = summary.ok_or_else(|| {
            FixtureError::Protocol(
                "nrfix gatt exited without closing WireInspection summary".to_owned(),
            )
        })?;
        verify_clean_close(&summary)?;
        Ok(summary)
    }
}

/// Fail-closed check matching Layer 2 `require_clean_close`: the closing WireInspection must show
/// an idle board (`mode == 0`, zero active connections/faults/bursts, zero resyncs).
pub fn verify_clean_close(summary: &serde_json::Value) -> Result<()> {
    let obj = summary.as_object().ok_or_else(|| {
        FixtureError::Protocol("closing WireInspection must be a JSON object".to_owned())
    })?;
    if obj.contains_key("event") {
        return Err(FixtureError::Protocol(
            "closing WireInspection must not be an event frame".to_owned(),
        ));
    }
    for (field, default_zero) in [
        ("mode", false),
        ("active_connections", false),
        ("active_fault_rules", false),
        ("active_burst_id", true),
        ("resyncs", false),
    ] {
        let value = match obj.get(field) {
            Some(v) => v.as_u64(),
            None if default_zero => Some(0),
            None => None,
        };
        if value != Some(0) {
            return Err(FixtureError::Protocol(format!(
                "closing WireInspection not clean idle: {field}={:?}",
                obj.get(field)
            )));
        }
    }
    Ok(())
}

impl Drop for NrfixOwner {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(b"{\"op\":\"finish\"}\n");
            let _ = stdin.flush();
            drop(stdin);
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.child.try_wait() {
                    if let Some(handle) = self.reader_thread.take() {
                        let _ = handle.join();
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
#[path = "fixture_tests.rs"]
mod tests;
