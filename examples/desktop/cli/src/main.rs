//! First-party `blehub` desktop CLI/server.
//!
//! One binary, two shapes: a one-shot CLI (`scan`, `doctor`, `status`) and a
//! `serve` daemon (Unix socket, stdio, and/or loopback HTTP + WebSocket) that
//! reuses the same host core.
//!
//! The app-facing surface is BLeng-through-Supervisor; this binary never touches
//! `BleHub` or the UniFFI layer directly. `status` is a pure front end: it talks to
//! a running daemon over its socket instead of assembling a second host.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use blehub::{AdvertisementObservation, BluetoothUuid, ScanOptions};
use blehub_testkit::environment::FakeBackend;
use bleng_host::{BackendChoice, Host, HostError, ScanEvent};
#[cfg(unix)]
use bleng_protocol::{
    ClientRequest, ConnectionPriorityDto, DeviceQueryKindDto, GattCharacteristicDto,
    GattServiceDto, NotificationModeDto, ScanFilters, ServerFrame, WriteTypeDto,
};
#[cfg(unix)]
use bleng_server::client::{self, ClientError, PeerSelector, Session, SubscriptionEvent};
#[cfg(unix)]
use bleng_server::serve;
use bleng_server::serve::OwnerSource;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};

#[cfg(unix)]
mod agent;

/// The dashboard this front end embeds: `build.rs` generates the table from
/// `frontends/dashboard/dist`. The library keeps no UI of its own.
#[cfg(unix)]
mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

const OPERATION_TIMEOUT_MS: u64 = 10_000;
/// The client must outwait the daemon's own operation terminal: a wait of exactly the same
/// length races it and reports a client-side timeout instead of the daemon's real answer.
const CLIENT_OPERATION_TIMEOUT_MS: u64 = OPERATION_TIMEOUT_MS + 5_000;
const DEFAULT_SCAN_SECS: u64 = 5;
const DEFAULT_GRACE_MS: u64 = 15_000;

#[derive(Parser)]
#[command(
    name = "bleng-desktop",
    about = "Desktop BLE CLI/server sample (macOS-first)",
    long_about = "One binary: one-shot commands that assemble their own host, and a \
                  `serve` daemon that owns one host and exposes it to local clients.

Carriers: a Unix domain socket (default), stdin/stdout for editor plugins, and a \
loopback dashboard + WebSocket for browsers. Every carrier speaks the same typed \
protocol, so a client can move between them and reattach.

`fake` is a development backend: it never touches a radio and is not RF evidence.",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Assemble the host, scan for a bounded window, print advertisements
    Scan(ScanArgs),
    /// Assemble the host and print capabilities and the adapter snapshot
    Doctor(DoctorArgs),
    /// Ask an already-running daemon for its state (does not assemble a host)
    Status(StatusArgs),
    /// List advertisements as a running daemon reports them (daemon client)
    #[cfg(unix)]
    Discover(DiscoverArgs),
    /// Connect, discover GATT and print the tree (daemon client)
    #[cfg(unix)]
    Gatt(GattArgs),
    /// Connect, read one characteristic, print the value (daemon client)
    #[cfg(unix)]
    Read(ReadArgs),
    /// Connect, write one characteristic (daemon client)
    #[cfg(unix)]
    Write(WriteArgs),
    /// Connect, subscribe and print notifications (daemon client)
    #[cfg(unix)]
    Subscribe(SubscribeArgs),
    /// Query the daemon's device inventory
    #[cfg(unix)]
    Devices(DevicesArgs),
    /// Ask the platform to associate a companion device (daemon client)
    #[cfg(unix)]
    Companion(CompanionArgs),
    /// Read the adapter snapshot, or enable/disable the radio
    #[cfg(unix)]
    Adapter(AdapterArgs),
    /// Connect and read or write one descriptor (daemon client)
    #[cfg(unix)]
    Descriptor(DescriptorArgs),
    /// Connect and read the connected RSSI (daemon client)
    #[cfg(unix)]
    Rssi(RssiArgs),
    /// Read the link's MTU facts, or request a larger one (daemon client)
    #[cfg(unix)]
    Mtu(MtuArgs),
    /// Ask for a connection priority; the answer is acceptance, not the mode
    #[cfg(unix)]
    Priority(PriorityArgs),
    /// Ask the platform to drop its cached GATT database for this link
    #[cfg(unix)]
    RefreshCache(RefreshCacheArgs),
    /// Create a bond (the terminal state comes from the platform)
    #[cfg(unix)]
    Bond(BondArgs),
    /// Remove a bond
    #[cfg(unix)]
    Unbond(UnbondArgs),
    /// Serve one host over a local carrier
    Serve(ServeArgs),
    /// Manage the macOS launchd agent that owns the daemon (writes the plist only)
    #[cfg(unix)]
    Agent(AgentArgs),
    /// Print this message
    Help,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BackendKind {
    /// In-memory development backend; never touches a radio and is not RF evidence.
    /// Not the default: a real run uses the platform radio.
    Fake,
    /// Rust CoreBluetooth backend (macOS; requires `--features apple-rust-backend`).
    /// The default, because a CLI run is meant to drive the real radio. No Swift toolchain,
    /// no UniFFI staging and no backend handoff.
    AppleRust,
}

impl BackendKind {
    /// The daemon-side owner source: the production choice, or the in-memory backend this sample
    /// links itself.
    fn source(self) -> OwnerSource {
        match self {
            Self::Fake => OwnerSource::backend(Arc::new(FakeBackend::new()), "fake"),
            Self::AppleRust => OwnerSource::Production(BackendChoice::AppleRust),
        }
    }

    /// One owner, assembled directly by the one-shot commands (they drive the host, not a daemon).
    async fn assemble(self) -> Result<Host, HostError> {
        match self {
            Self::Fake => Host::assemble_with(Arc::new(FakeBackend::new()), "fake").await,
            Self::AppleRust => Host::assemble(BackendChoice::AppleRust).await,
        }
    }

    /// The value the CLI accepts, which is also what the launchd plist records.
    fn cli_name(self) -> &'static str {
        match self {
            Self::Fake => "fake",
            Self::AppleRust => "apple-rust",
        }
    }
}

#[derive(Args)]
struct ScanArgs {
    #[arg(long, value_enum, default_value_t = BackendKind::AppleRust)]
    backend: BackendKind,
    /// Scan duration in seconds
    #[arg(long, default_value_t = DEFAULT_SCAN_SECS)]
    timeout: u64,
    /// Filter by a service UUID (16/32/128-bit)
    #[arg(long)]
    service: Option<String>,
    /// Filter by a local-name prefix
    #[arg(long)]
    name_prefix: Option<String>,
    /// Emit one JSON object per advertisement
    #[arg(long)]
    json: bool,
}

impl ScanArgs {
    fn scan_options(&self) -> Result<ScanOptions, CliError> {
        let mut options = ScanOptions::default();
        if let Some(service) = &self.service {
            let uuid = BluetoothUuid::canonicalize(service).ok_or_else(|| {
                CliError::Usage(format!("`{service}` is not a valid Bluetooth UUID"))
            })?;
            options.service_uuids = vec![uuid];
        }
        if let Some(prefix) = &self.name_prefix {
            options.name_prefix = Some(prefix.clone());
        }
        Ok(options)
    }
}

#[derive(Args)]
struct DoctorArgs {
    #[arg(long, value_enum, default_value_t = BackendKind::AppleRust)]
    backend: BackendKind,
}

#[derive(Args)]
struct StatusArgs {
    /// Unix domain socket of the running daemon
    #[arg(long)]
    socket: Option<PathBuf>,
}

/// Scan a running daemon's radio through the same protocol every other client uses.
///
/// The filters are forwarded to the platform's scan predicate: the daemon (and the
/// backend under it) decides what is reported, so a filtered run is not a truncation
/// of an unfiltered stream.
#[cfg(unix)]
#[derive(Args)]
struct DiscoverArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Scan duration in seconds
    #[arg(long, default_value_t = DEFAULT_SCAN_SECS)]
    timeout: u64,
    /// Require one of these service UUIDs (repeatable; 16/32/128-bit)
    #[arg(long = "service")]
    services: Vec<String>,
    /// Require the local name to start with this prefix
    #[arg(long)]
    name_prefix: Option<String>,
    /// Require this exact local name
    #[arg(long)]
    exact_name: Option<String>,
    /// Require an advertisement RSSI at or above this value (dBm)
    #[arg(long, allow_hyphen_values = true)]
    min_rssi: Option<i16>,
    /// Report one device more than once instead of collapsing duplicates
    #[arg(long)]
    duplicates: bool,
}

impl DiscoverArgs {
    fn filters(&self) -> ScanFilters {
        ScanFilters {
            service_uuids: self.services.clone(),
            name_prefix: self.name_prefix.clone(),
            exact_name: self.exact_name.clone(),
            min_rssi: self.min_rssi,
            allow_duplicates: self.duplicates,
            ..ScanFilters::default()
        }
    }
}

/// Options shared by every command that talks to a running daemon.
#[cfg(unix)]
#[derive(Args)]
pub struct ClientArgs {
    /// Unix domain socket of the running daemon
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Emit one JSON object per frame
    #[arg(long)]
    json: bool,
}

/// How the caller names the peer it wants.
#[cfg(unix)]
#[derive(Args)]
struct PeerArgs {
    /// Peripheral id from `blehub scan --json`
    #[arg(long, conflicts_with = "name")]
    peripheral: Option<String>,
    /// Local-name substring; scans until one peer matches
    #[arg(long, conflicts_with = "peripheral")]
    name: Option<String>,
    /// Scan window used for `--name`, in seconds
    #[arg(long, default_value_t = 10)]
    scan_timeout: u64,
    /// Ask for a standing link: connect whenever the peer appears. Android and Apple both
    /// wait for the peer; the development fake refuses with a typed error.
    #[arg(long)]
    auto_connect: bool,
}

#[cfg(unix)]
impl PeerArgs {
    fn selector(&self) -> PeerSelector {
        PeerSelector {
            peripheral: self.peripheral.clone(),
            name: self.name.clone(),
            scan_timeout: Duration::from_secs(self.scan_timeout),
        }
    }
}

#[cfg(unix)]
#[derive(Args)]
struct GattArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[cfg(unix)]
#[derive(Args)]
struct ReadArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    characteristic: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    service: Option<String>,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, ValueEnum)]
enum WriteKind {
    WithResponse,
    WithoutResponse,
}

#[cfg(unix)]
impl From<WriteKind> for WriteTypeDto {
    fn from(value: WriteKind) -> Self {
        match value {
            WriteKind::WithResponse => Self::WithResponse,
            WriteKind::WithoutResponse => Self::WithoutResponse,
        }
    }
}

#[cfg(unix)]
#[derive(Args)]
struct WriteArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    characteristic: String,
    /// Value as UTF-8 text, or hex when --hex is given
    value: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    service: Option<String>,
    /// The value is hex bytes instead of UTF-8 text
    #[arg(long)]
    hex: bool,
    /// Write type
    #[arg(long, value_enum, default_value_t = WriteKind::WithResponse)]
    write_type: WriteKind,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, ValueEnum)]
enum SubscriptionMode {
    Default,
    Notification,
    Indication,
}

#[cfg(unix)]
impl From<SubscriptionMode> for NotificationModeDto {
    fn from(value: SubscriptionMode) -> Self {
        match value {
            SubscriptionMode::Default => Self::PlatformDefault,
            SubscriptionMode::Notification => Self::Notification,
            SubscriptionMode::Indication => Self::Indication,
        }
    }
}

#[cfg(unix)]
#[derive(Args)]
struct SubscribeArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    characteristic: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    service: Option<String>,
    /// Requested mode
    #[arg(long, value_enum, default_value_t = SubscriptionMode::Default)]
    mode: SubscriptionMode,
    /// Stop after this many notifications
    #[arg(long)]
    count: Option<u32>,
    /// Stop after this many seconds (default 5)
    #[arg(long, default_value_t = 5)]
    timeout: u64,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, ValueEnum)]
enum InventoryKind {
    Connected,
    Bonded,
    Companion,
}

#[cfg(unix)]
impl From<InventoryKind> for DeviceQueryKindDto {
    fn from(value: InventoryKind) -> Self {
        match value {
            InventoryKind::Connected => Self::Connected,
            InventoryKind::Bonded => Self::Bonded,
            InventoryKind::Companion => Self::Companion,
        }
    }
}

#[cfg(unix)]
#[derive(Args)]
struct DevicesArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Which inventory to ask for
    #[arg(value_enum, default_value_t = InventoryKind::Connected)]
    kind: InventoryKind,
    /// Service UUID the platform must filter on (Apple requires at least one)
    #[arg(long = "service")]
    services: Vec<String>,
}

/// A companion association is a platform receipt, not a device and not a link. The
/// companion inventory (`blehub devices companion`) is the list.
#[cfg(unix)]
#[derive(Args)]
struct CompanionArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Service UUID the platform's chooser filters candidates on (repeatable)
    #[arg(long = "service", required = true)]
    services: Vec<String>,
    /// Label the chooser shows for this request
    #[arg(long)]
    display_name: Option<String>,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, ValueEnum)]
enum AdapterAction {
    Status,
    On,
    Off,
}

#[cfg(unix)]
#[derive(Args)]
struct AdapterArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Read the current snapshot, or accept an on/off request
    #[arg(value_enum, default_value_t = AdapterAction::Status)]
    action: AdapterAction,
}

#[cfg(unix)]
#[derive(Args)]
struct DescriptorArgs {
    #[command(subcommand)]
    action: DescriptorAction,
}

#[cfg(unix)]
#[derive(Subcommand)]
enum DescriptorAction {
    /// Connect, discover and read one descriptor (daemon client)
    Read(DescriptorReadArgs),
    /// Connect, discover and write one descriptor (daemon client)
    Write(DescriptorWriteArgs),
}

#[cfg(unix)]
#[derive(Args)]
struct DescriptorReadArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Characteristic UUID that owns the descriptor
    characteristic: String,
    /// Descriptor UUID
    descriptor: String,
    /// Restrict the characteristic lookup to this service UUID
    #[arg(long)]
    service: Option<String>,
}

#[cfg(unix)]
#[derive(Args)]
struct DescriptorWriteArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Characteristic UUID that owns the descriptor
    characteristic: String,
    /// Descriptor UUID
    descriptor: String,
    /// Value as UTF-8 text, or hex when --hex is given
    value: String,
    /// Restrict the characteristic lookup to this service UUID
    #[arg(long)]
    service: Option<String>,
    /// The value is hex bytes instead of UTF-8 text
    #[arg(long)]
    hex: bool,
}

#[cfg(unix)]
#[derive(Args)]
struct RssiArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[cfg(unix)]
#[derive(Args)]
struct MtuArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Request a larger MTU instead of reading the current facts
    #[arg(long)]
    request: Option<u16>,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, ValueEnum)]
enum PriorityKind {
    Low,
    Balanced,
    High,
}

#[cfg(unix)]
impl From<PriorityKind> for ConnectionPriorityDto {
    fn from(value: PriorityKind) -> Self {
        match value {
            PriorityKind::Low => Self::LowPower,
            PriorityKind::Balanced => Self::Balanced,
            PriorityKind::High => Self::High,
        }
    }
}

#[cfg(unix)]
#[derive(Args)]
struct PriorityArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Requested connection priority
    #[arg(value_enum)]
    priority: PriorityKind,
}

#[cfg(unix)]
#[derive(Args)]
struct RefreshCacheArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[cfg(unix)]
#[derive(Args)]
struct BondArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Optional PIN for a legacy pairing flow
    #[arg(long)]
    pin: Option<String>,
}

#[cfg(unix)]
#[derive(Args)]
struct UnbondArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[derive(Args)]
struct ServeArgs {
    #[arg(long, value_enum, default_value_t = BackendKind::AppleRust)]
    backend: BackendKind,
    /// Unix domain socket path
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Do not bind the Unix domain socket
    #[arg(long)]
    no_socket: bool,
    /// Serve one client over stdin/stdout (editor plugins)
    #[arg(long, conflicts_with_all = ["socket", "no_socket", "http", "once"])]
    stdio: bool,
    /// Also serve the dashboard + WebSocket on a loopback address (e.g. 127.0.0.1:7654)
    #[arg(long, value_name = "ADDR")]
    http: Option<SocketAddr>,
    /// Where to write the per-install token (default: <socket>.token, mode 0600)
    #[arg(long, requires = "http", value_name = "PATH")]
    token_file: Option<PathBuf>,
    /// Reattach grace window in milliseconds
    #[arg(long, default_value_t = DEFAULT_GRACE_MS)]
    grace_ms: u64,
    /// Log one compact line per lifecycle fact (client, scan, connection) to stderr
    #[arg(long)]
    verbose: bool,
    /// Serve one Unix socket client, then exit
    #[arg(long, conflicts_with_all = ["http", "no_socket", "stdio"])]
    once: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    // Usage errors are clap's: they exit 2 with the generated help.
    let cli = Cli::parse();
    match run(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("blehub: {message}");
            ExitCode::from(2)
        }
        Err(CliError::Host(error)) => {
            eprintln!("blehub: {error}");
            ExitCode::FAILURE
        }
        Err(CliError::Serve(message)) => {
            eprintln!("blehub: {message}");
            ExitCode::FAILURE
        }
        Err(CliError::Client(error)) => {
            eprintln!("blehub: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    Host(HostError),
    Serve(String),
    Client(ClientError),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message) => write!(formatter, "{message}"),
            Self::Host(error) => write!(formatter, "{error}"),
            Self::Serve(message) => write!(formatter, "{message}"),
            Self::Client(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<HostError> for CliError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<ClientError> for CliError {
    fn from(error: ClientError) -> Self {
        Self::Client(error)
    }
}

async fn run(command: Command) -> Result<(), CliError> {
    match command {
        Command::Scan(args) => cmd_scan(args).await,
        Command::Doctor(args) => cmd_doctor(args).await,
        Command::Status(args) => cmd_status(args).await,
        #[cfg(unix)]
        Command::Discover(args) => cmd_discover(args).await,
        #[cfg(unix)]
        Command::Gatt(args) => cmd_gatt(args).await,
        #[cfg(unix)]
        Command::Read(args) => cmd_read(args).await,
        #[cfg(unix)]
        Command::Write(args) => cmd_write(args).await,
        #[cfg(unix)]
        Command::Subscribe(args) => cmd_subscribe(args).await,
        #[cfg(unix)]
        Command::Devices(args) => cmd_devices(args).await,
        #[cfg(unix)]
        Command::Companion(args) => cmd_companion(args).await,
        #[cfg(unix)]
        Command::Adapter(args) => cmd_adapter(args).await,
        #[cfg(unix)]
        Command::Descriptor(args) => cmd_descriptor(args).await,
        #[cfg(unix)]
        Command::Rssi(args) => cmd_rssi(args).await,
        #[cfg(unix)]
        Command::Mtu(args) => cmd_mtu(args).await,
        #[cfg(unix)]
        Command::Priority(args) => cmd_priority(args).await,
        #[cfg(unix)]
        Command::RefreshCache(args) => cmd_refresh_cache(args).await,
        #[cfg(unix)]
        Command::Bond(args) => cmd_bond(args).await,
        #[cfg(unix)]
        Command::Unbond(args) => cmd_unbond(args).await,
        Command::Serve(args) => cmd_serve(args).await,
        #[cfg(unix)]
        Command::Agent(args) => cmd_agent(args).await,
        Command::Help => {
            Cli::command().print_long_help().ok();
            println!();
            Ok(())
        }
    }
}

async fn cmd_scan(args: ScanArgs) -> Result<(), CliError> {
    let mut host = args.backend.assemble().await?;
    print_host_banner(&host, args.json);

    let options = args.scan_options()?;
    let scan = host.begin_scan(options)?;
    let session = match scan.wait_started(OPERATION_TIMEOUT_MS).await {
        Ok(session) => session,
        Err(error) => {
            let _ = host.shutdown().await;
            return Err(error.into());
        }
    };
    if !args.json {
        println!("scan started (session {})", session.value);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(args.timeout);
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline - now;
        match tokio::time::timeout(remaining, scan.next_event()).await {
            Ok(Ok(ScanEvent::Advertisement { advertisement })) => {
                print_advertisement(&advertisement, args.json);
            }
            // The confirmed start comes from `wait_started`; the lane only
            // delivers advertisements and its terminal.
            Ok(Ok(ScanEvent::Started { .. })) => {}
            Ok(Ok(ScanEvent::Stopped { .. })) => break,
            Ok(Err(error)) => {
                eprintln!("blehub: scan delivery: {error}");
                break;
            }
            Err(_) => break,
        }
    }

    host.stop_scan(session, OPERATION_TIMEOUT_MS).await?;
    let resources = host.shutdown().await?;
    if !args.json {
        println!("cleanup: {resources:?}");
    }
    Ok(())
}

async fn cmd_doctor(args: DoctorArgs) -> Result<(), CliError> {
    let mut host = args.backend.assemble().await?;

    let capabilities = host.capabilities();
    println!("backend: {}", args.backend.source().label());
    println!("platform: {:?}", capabilities.platform);
    println!("contract version: {}", capabilities.contract_version);
    println!(
        "duplicate scan results: {}",
        capabilities.supports_duplicate_scan_results
    );
    println!(
        "connectable flag: {}",
        capabilities.supports_connectable_flag
    );
    println!("read rssi: {}", capabilities.supports_read_rssi);
    println!(
        "required notification: {}",
        capabilities.supports_required_notification
    );
    println!(
        "required indication: {}",
        capabilities.supports_required_indication
    );
    println!(
        "reports actual notification mode: {}",
        capabilities.reports_actual_notification_mode
    );

    let snapshot = host.adapter_snapshot();
    println!("adapter state: {:?}", snapshot.state);
    println!("scan authorization: {:?}", snapshot.scan_authorization);
    println!(
        "connection authorization: {:?}",
        snapshot.connection_authorization
    );
    println!("adapter name: {:?}", snapshot.name);
    println!("owner context: {:?}", host.context());

    let resources = host.shutdown().await?;
    println!("cleanup: {resources:?}");
    Ok(())
}

async fn cmd_status(args: StatusArgs) -> Result<(), CliError> {
    let socket = args.socket.unwrap_or_else(default_socket_path);
    #[cfg(unix)]
    {
        let report = client::status(&socket).await.map_err(|error| {
            CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)"))
        })?;
        println!("client id: {}", report.client_id);
        println!("platform: {}", report.platform);
        println!("adapter: {}", report.adapter);
        println!("contract version: {}", report.contract_version);
        match report.scan_session {
            Some(session) => println!("scan: active (session {session})"),
            None => println!("scan: idle"),
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        Err(CliError::Serve(
            "`status` requires a Unix domain socket (Unix only)".to_owned(),
        ))
    }
}

/// Lists what the running daemon's radio reports, with the same filters a browser or
/// editor plugin sends. No host is assembled here: this is a pure client.
async fn cmd_discover(args: DiscoverArgs) -> Result<(), CliError> {
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let filters = args.filters();
    // Refuse an unusable filter locally: the daemon would report it as a protocol
    // error frame, which reads like a transport problem instead of a usage mistake.
    filters
        .scan_options()
        .map_err(|error| CliError::Usage(error.to_string()))?;
    let window = Duration::from_secs(args.timeout);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    session
        .send(ClientRequest::ScanStart {
            millis: Some(args.timeout.saturating_mul(1000)),
            filters,
        })
        .await?;

    let budget = window + Duration::from_secs(5);
    let deadline = tokio::time::Instant::now() + budget;
    let mut seen = 0usize;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            session.close().await;
            return Err(CliError::Serve(format!(
                "the daemon did not finish its {}s scan within {}s",
                args.timeout,
                budget.as_secs()
            )));
        }
        match session.next(remaining).await {
            Ok(ServerFrame::Event {
                peripheral,
                rssi,
                name,
                services,
            }) => {
                seen += 1;
                if args.client.json {
                    println!(
                        "{}",
                        serde_json::json!({
                            "peripheral": peripheral,
                            "name": name,
                            "rssi": rssi,
                            "services": services,
                        })
                    );
                } else {
                    let label = name.as_deref().unwrap_or("<unnamed>");
                    let signal = rssi
                        .map(|value| format!("{value} dBm"))
                        .unwrap_or_else(|| "? dBm".to_owned());
                    println!(
                        "{signal} {label} [{}] peripheral={peripheral}",
                        services.join(",")
                    );
                }
            }
            Ok(ServerFrame::ScanStarted { session: started }) => {
                if !args.client.json {
                    println!("scan started (session {started})");
                }
            }
            Ok(ServerFrame::ScanDone { .. }) => break,
            Ok(ServerFrame::Busy { owner }) => {
                // Watching someone else's scan would silently ignore the filters this
                // client asked for, so the answer is a refusal instead.
                session.close().await;
                return Err(CliError::Serve(format!(
                    "the daemon's scan is owned by {owner}; stop it (or wait for it) before `discover`"
                )));
            }
            Ok(ServerFrame::Adapter { .. }) => {}
            Ok(other) => {
                session.close().await;
                return Err(CliError::Serve(format!(
                    "unexpected frame while scanning: {other:?}"
                )));
            }
            Err(error) => {
                session.close().await;
                return Err(error.into());
            }
        }
    }
    session.close().await;
    if !args.client.json {
        println!("scan finished: {seen} advertisement(s)");
    }
    Ok(())
}

async fn cmd_serve(args: ServeArgs) -> Result<(), CliError> {
    let socket_path = args.socket.clone().unwrap_or_else(default_socket_path);
    #[cfg(unix)]
    {
        let options = serve::ServeOptions {
            grace: Duration::from_millis(args.grace_ms),
            queue_capacity: 256,
            verbose: args.verbose,
        };

        if args.stdio {
            // Frames go to stdout; diagnostics stay on stderr.
            serve::serve_stdio(args.backend.source(), options)
                .await
                .map_err(|error| CliError::Serve(error.to_string()))?;
            return Ok(());
        }
        if args.once {
            serve::serve_once(args.backend.source(), &socket_path)
                .await
                .map_err(|error| CliError::Serve(error.to_string()))?;
            return Ok(());
        }

        let http = args.http.map(|addr| {
            let token_file = args.token_file.clone().unwrap_or_else(|| {
                let mut name = socket_path.clone().into_os_string();
                name.push(".token");
                PathBuf::from(name)
            });
            serve::HttpOptions {
                addr,
                token_file: Some(token_file),
            }
        });
        let socket = if args.no_socket {
            None
        } else {
            Some(socket_path.as_path())
        };
        serve::serve_config_with_dashboard(
            args.backend.source(),
            socket,
            http,
            options,
            Some(serve::DashboardAssets {
                index: assets::index,
                lookup: assets::lookup,
            }),
        )
        .await
        .map_err(|error| CliError::Serve(error.to_string()))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (&args, socket_path);
        Err(CliError::Serve(
            "`serve` requires a Unix domain socket (Unix only)".to_owned(),
        ))
    }
}

fn default_socket_path() -> PathBuf {
    // `BLENG_DESKTOP_SOCKET` is how a user follows the agent's pinned socket without repeating
    // `--socket` on every command: `bleng-desktop agent install` prints the exact export line.
    if let Some(path) = std::env::var_os("BLENG_DESKTOP_SOCKET") {
        return PathBuf::from(path);
    }
    match runtime_dir() {
        Some(dir) => dir.join("bleng-desktop").join("desktop.sock"),
        None => std::env::temp_dir().join("bleng-desktop-window.sock"),
    }
}

#[cfg(unix)]
#[derive(Args)]
struct AgentArgs {
    #[command(subcommand)]
    action: AgentAction,
}

#[cfg(unix)]
#[derive(Subcommand)]
enum AgentAction {
    /// Write the launchd plist (does not load it; prints the command a person runs)
    Install(AgentInstallArgs),
    /// Report the plist and whether a daemon answers on its socket
    Status(AgentStatusArgs),
    /// Remove the plist (a running daemon is left alone)
    Uninstall(AgentUninstallArgs),
}

#[cfg(unix)]
#[derive(Args)]
struct AgentInstallArgs {
    /// Backend the agent's daemon serves; recorded in the plist, not read at run time
    #[arg(long, value_enum, default_value_t = BackendKind::AppleRust)]
    backend: BackendKind,
    /// Socket the agent's daemon owns
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Directory to write the plist into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[cfg(unix)]
#[derive(Args)]
struct AgentStatusArgs {
    /// Socket the agent's daemon is expected to own
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Directory the plist was written into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[cfg(unix)]
#[derive(Args)]
struct AgentUninstallArgs {
    /// Directory the plist was written into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// The agent's declaration, resolved from the flags and the user's home.
#[cfg(unix)]
fn agent_plan(
    program: PathBuf,
    backend: BackendKind,
    socket: Option<PathBuf>,
    directory: Option<PathBuf>,
) -> Result<agent::AgentPlan, CliError> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| CliError::Serve("HOME is not set; cannot locate ~/Library".to_owned()))?;
    let mut plan = agent::AgentPlan::for_home(&home, program, backend.cli_name().to_owned());
    if let Some(directory) = directory {
        plan.plist_path = directory.join(format!("{}.plist", agent::LABEL));
    }
    if let Some(socket) = socket {
        plan.socket = socket;
    }
    Ok(plan)
}

#[cfg(unix)]
async fn cmd_agent(args: AgentArgs) -> Result<(), CliError> {
    if !cfg!(target_os = "macos") {
        return Err(CliError::Usage(
            "`agent` manages launchd jobs, which exist only on macOS".to_owned(),
        ));
    }
    match args.action {
        AgentAction::Install(args) => {
            let program = std::env::current_exe().map_err(|error| {
                CliError::Serve(format!("cannot resolve the running binary: {error}"))
            })?;
            // An absolute, symlink-free path: the job is exec'd by launchd, not by a shell.
            let program = std::fs::canonicalize(&program).unwrap_or(program);
            let plan = agent_plan(program, args.backend, args.socket, args.directory)?;
            plan.write().map_err(CliError::Serve)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "label": agent::LABEL,
                        "plist": plan.plist_path,
                        "program": plan.program,
                        "backend": plan.backend,
                        "socket": plan.socket,
                        "stdout": plan.stdout_log,
                        "stderr": plan.stderr_log,
                        "loaded": false,
                    })
                );
                return Ok(());
            }
            println!("agent: label {}", agent::LABEL);
            println!("agent: wrote {}", plan.plist_path.display());
            println!(
                "agent: program {} (backend {})",
                plan.program.display(),
                plan.backend
            );
            println!("agent: socket {}", plan.socket.display());
            println!(
                "agent: logs {} + {}",
                plan.stdout_log.display(),
                plan.stderr_log.display()
            );
            if plan.program.to_string_lossy().contains("/.work/") {
                println!(
                    "agent: note: that binary is a build artifact under .work; re-run \
                     `bleng-desktop agent install` from the build you want to keep (a release build, \
                     or after `pixi run just work-clean`)"
                );
            }
            println!(
                "agent: reach that daemon from a shell with\n        export BLENG_DESKTOP_SOCKET=\"{}\"",
                plan.socket.display()
            );
            println!(
                "agent: not loaded yet — launchd reads ~/Library/LaunchAgents at login, or load \
                 it now (human step, this command never runs launchctl):"
            );
            for line in plan.human_commands().lines() {
                println!("        {line}");
            }
            println!(
                "agent: the first start asks macOS for Bluetooth permission — the terminal's \
                 grant does not carry over to a launchd job. Answer the prompt (or add `blehub` \
                 in System Settings → Privacy & Security → Bluetooth); until then the job fails \
                 closed and launchd retries it."
            );
            Ok(())
        }
        AgentAction::Status(args) => {
            let program =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bleng-desktop"));
            let program = std::fs::canonicalize(&program).unwrap_or(program);
            let plan = agent_plan(program, BackendKind::Fake, args.socket, args.directory)?;
            let installed = agent::installed_plist(&plan.plist_path).is_some();
            let owner = serve::probe_owner(&plan.socket).await;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "label": agent::LABEL,
                        "plist": plan.plist_path,
                        "installed": installed,
                        "socket": plan.socket,
                        "owner": owner,
                    })
                );
                return Ok(());
            }
            println!("agent: label {}", agent::LABEL);
            println!(
                "agent: plist {} ({})",
                plan.plist_path.display(),
                if installed { "installed" } else { "missing" }
            );
            match &owner {
                Some(owner) => println!(
                    "agent: socket {} (answering: {owner})",
                    plan.socket.display()
                ),
                None => {
                    println!(
                        "agent: socket {} (no daemon answers)",
                        plan.socket.display()
                    );
                    if installed {
                        // The plist exists but nothing is listening: the job's own output is
                        // the only place that says why (a backend that is not linked into
                        // the binary, a port/path clash, a crash loop).
                        println!(
                            "agent: the job's output is in {} (and `launchctl print \
                             gui/$(id -u)/{}` shows its state)",
                            plan.stderr_log.display(),
                            agent::LABEL
                        );
                    }
                }
            }
            Ok(())
        }
        AgentAction::Uninstall(args) => {
            let program =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bleng-desktop"));
            let plan = agent_plan(program, BackendKind::Fake, None, args.directory)?;
            let removed = agent::remove(&plan.plist_path).map_err(CliError::Serve)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({"plist": plan.plist_path, "removed": removed})
                );
                return Ok(());
            }
            if removed {
                println!("agent: removed {}", plan.plist_path.display());
            } else {
                println!("agent: no plist at {}", plan.plist_path.display());
            }
            println!(
                "agent: a job loaded in this login session keeps running; a person stops it \
                 with: launchctl bootout gui/$(id -u)/{}",
                agent::LABEL
            );
            Ok(())
        }
    }
}

/// Per-user runtime directory on Linux (`$XDG_RUNTIME_DIR`, normally `0700`).
/// macOS has none, but its `temp_dir()` is already per-user, so the default stays
/// there.
#[cfg(target_os = "linux")]
fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

#[cfg(not(target_os = "linux"))]
fn runtime_dir() -> Option<PathBuf> {
    None
}

fn print_host_banner(host: &Host, json: bool) {
    if json {
        return;
    }
    let capabilities = host.capabilities();
    let snapshot = host.adapter_snapshot();
    println!(
        "backend: {:?} (contract {})",
        capabilities.platform, capabilities.contract_version
    );
    println!(
        "adapter: {:?} scan={:?} connection={:?}",
        snapshot.state, snapshot.scan_authorization, snapshot.connection_authorization
    );
    if let Some(name) = &snapshot.name {
        println!("adapter name: {name}");
    }
}

fn print_advertisement(advertisement: &AdvertisementObservation, json: bool) {
    if json {
        let name = escape_json(advertisement.local_name.as_deref().unwrap_or_default());
        let rssi = advertisement
            .rssi
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".to_owned());
        let services = advertisement
            .advertised_services
            .iter()
            .map(|uuid| format!("\"{}\"", escape_json(&uuid.value)))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{{\"peripheral\":{},\"name\":\"{}\",\"rssi\":{},\"services\":[{}]}}",
            advertisement.peripheral_id.value, name, rssi, services
        );
        return;
    }

    let name = advertisement.local_name.as_deref().unwrap_or("<unnamed>");
    let rssi = advertisement
        .rssi
        .map(|value| format!("{value} dBm"))
        .unwrap_or_else(|| "? dBm".to_owned());
    let services = advertisement
        .advertised_services
        .iter()
        .map(|uuid| uuid.value.as_str())
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "  {rssi:>9}  {name}  [{services}]  peripheral={}",
        advertisement.peripheral_id.value
    );
}

fn escape_json(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            control if (control as u32) < 0x20 => escaped.push(' '),
            other => escaped.push(other),
        }
    }
    escaped
}

// ---------------------------------------------------------------------------
// Daemon-client commands: one lease, one bounded flow, clean disconnect.
//
// These are front ends: they never assemble a host and never touch BLE
// semantics. `--name` scans, resolves and connects inside the same lease, so a
// script has no state to keep between invocations.
// ---------------------------------------------------------------------------

#[cfg(unix)]
const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(unix)]
fn operation_timeout() -> Duration {
    Duration::from_millis(CLIENT_OPERATION_TIMEOUT_MS)
}

/// Open one lease, resolve the peer and connect.
#[cfg(unix)]
async fn connect_for(args: &ClientArgs, peer: &PeerArgs) -> Result<(Session, String), CliError> {
    let socket = args.socket.clone().unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    let peripheral = client::resolve_peer(&mut session, &peer.selector()).await?;
    if !args.json {
        println!("peer: {peripheral}");
    }
    let connection =
        client::connect_peer(&mut session, &peripheral, peer.auto_connect, CLIENT_TIMEOUT).await?;
    if !args.json {
        println!("connection: {connection}");
    }
    Ok((session, connection))
}

/// Disconnect and leave the lease; the work is already done either way.
#[cfg(unix)]
async fn release(mut session: Session, connection: &str) {
    let _ = client::disconnect_peer(&mut session, connection, CLIENT_TIMEOUT).await;
    session.close().await;
}

/// Run one operation against a fresh lease and release the connection whether it succeeded
/// or not. A failed command must not leave the link up until the daemon's grace expires: that
/// window is what made the next scan miss the peer's resumed advertisement.
#[cfg(unix)]
macro_rules! with_peer {
    ($args:expr, $peer:expr, |$session:ident, $connection:ident| $body:block) => {{
        let (mut $session, $connection) = connect_for(&$args, &$peer).await?;
        let outcome = async $body.await;
        release($session, &$connection).await;
        outcome
    }};
}

#[cfg(unix)]
fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(unix)]
fn text_of(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then(|| text.to_owned())
}

#[cfg(unix)]
fn print_bytes(bytes: &[u8]) {
    match text_of(bytes) {
        Some(text) => println!("value: {text:?} ({})", hex_bytes(bytes)),
        None => println!("value: {}", hex_bytes(bytes)),
    }
}

#[cfg(unix)]
fn properties_text(properties: &bleng_protocol::PropertiesDto) -> String {
    let mut parts = Vec::new();
    if properties.readable {
        parts.push("read");
    }
    if properties.writable_with_response {
        parts.push("write");
    }
    if properties.writable_without_response {
        parts.push("write-without-response");
    }
    if properties.notifiable {
        parts.push("notify");
    }
    if properties.indicatable {
        parts.push("indicate");
    }
    parts.join(" ")
}

#[cfg(unix)]
fn print_gatt(view: &client::GattView) {
    println!("gatt session: {}", view.session);
    for service in &view.services {
        let kind = if !service.primary {
            "secondary"
        } else {
            "primary"
        };
        println!("service {} ({kind}, id {})", service.uuid, service.id);
        for characteristic in &service.characteristics {
            println!(
                "  characteristic {} (id {}) [{}]",
                characteristic.uuid,
                characteristic.id,
                properties_text(&characteristic.properties)
            );
            for descriptor in &characteristic.descriptors {
                println!("    descriptor {} (id {})", descriptor.uuid, descriptor.id);
            }
        }
    }
}

#[cfg(unix)]
fn resolve<'a>(
    services: &'a [GattServiceDto],
    uuid: &str,
    service: Option<&str>,
) -> Result<(String, &'a GattCharacteristicDto), CliError> {
    client::find_characteristic(services, uuid, service)
        .map_err(|message| CliError::Usage(message.to_owned()))
}

#[cfg(unix)]
async fn cmd_gatt(args: GattArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "services": view.services,
                })
            );
        } else {
            print_gatt(&view);
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_read(args: ReadArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let value = client::read_characteristic(
            &mut session,
            &connection,
            &view.session,
            &characteristic,
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "value": bleng_protocol::base64_encode(&value),
                    "hex": hex_bytes(&value),
                    "text": text_of(&value),
                })
            );
        } else {
            println!("characteristic: {}", args.characteristic);
            print_bytes(&value);
        }
        Ok(())
    })
}

#[cfg(unix)]
fn parse_value(args: &WriteArgs) -> Result<Vec<u8>, CliError> {
    parse_bytes(&args.value, args.hex)
}

/// UTF-8 text unless `hex`, in which case spaces/colons/dashes are ignored between bytes.
#[cfg(unix)]
fn parse_bytes(value: &str, hex: bool) -> Result<Vec<u8>, CliError> {
    if !hex {
        return Ok(value.as_bytes().to_vec());
    }
    let digits: String = value
        .chars()
        .filter(|character| !matches!(character, ' ' | ':' | '-'))
        .collect();
    if !digits.len().is_multiple_of(2)
        || !digits
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err(CliError::Usage(format!(
            "--hex value must be an even number of hex digits, got {value:?}"
        )));
    }
    let mut bytes = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_bytes().chunks(2) {
        let text = std::str::from_utf8(pair).unwrap_or_default();
        bytes.push(
            u8::from_str_radix(text, 16)
                .map_err(|error| CliError::Usage(format!("invalid hex byte {text:?}: {error}")))?,
        );
    }
    Ok(bytes)
}

#[cfg(unix)]
async fn cmd_write(args: WriteArgs) -> Result<(), CliError> {
    let value = parse_value(&args)?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        client::write_characteristic(
            &mut session,
            &connection,
            &view.session,
            &characteristic,
            &value,
            args.write_type.into(),
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "written": true,
                    "hex": hex_bytes(&value),
                })
            );
        } else {
            println!("written {} ({} bytes)", args.characteristic, value.len());
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_subscribe(args: SubscribeArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, _) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let subscription = client::subscribe(
            &mut session,
            &connection,
            &view.session,
            &characteristic,
            args.mode.into(),
            operation_timeout(),
        )
        .await?;
        if !args.client.json {
            println!("subscribed: {subscription}");
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(args.timeout);
        let mut seen = 0_u32;
        loop {
            if args.count.is_some_and(|count| seen >= count) {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match client::next_subscription_event(&mut session, remaining).await {
                Ok(SubscriptionEvent::Notification {
                    characteristic,
                    value,
                }) => {
                    seen += 1;
                    if args.client.json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "type": "notification",
                                "characteristic": characteristic,
                                "value": bleng_protocol::base64_encode(&value),
                                "hex": hex_bytes(&value),
                                "text": text_of(&value),
                            })
                        );
                    } else {
                        print!("[{characteristic}] ");
                        print_bytes(&value);
                    }
                }
                Ok(SubscriptionEvent::Ended { reason }) => {
                    if args.client.json {
                        println!("{}", serde_json::json!({"type": "ended", "reason": reason}));
                    } else {
                        println!("subscription ended: {reason}");
                    }
                    break;
                }
                Err(ClientError::Timeout) => {
                    if args.count.is_some() {
                        // Keep waiting for the requested count until the deadline.
                        continue;
                    }
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        let _ = client::unsubscribe(
            &mut session,
            &connection,
            &view.session,
            &subscription,
            operation_timeout(),
        )
        .await;
        Ok(())
    })
}

#[cfg(unix)]
/// Asks the platform for a companion association. Success is the platform's receipt; the
/// companion inventory is the list, and a platform without a companion model refuses.
async fn cmd_companion(args: CompanionArgs) -> Result<(), CliError> {
    // Validate locally: an unusable UUID is a usage error, not a daemon round trip.
    for service in &args.services {
        if BluetoothUuid::canonicalize(service).is_none() {
            return Err(CliError::Usage(format!(
                "`{service}` is not a valid Bluetooth UUID"
            )));
        }
    }
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    session
        .send(ClientRequest::AssociateCompanion {
            service_uuids: args.services.clone(),
            display_name: args.display_name.clone(),
        })
        .await?;
    let outcome = session
        .expect(
            Duration::from_millis(CLIENT_OPERATION_TIMEOUT_MS),
            |frame| matches!(frame, ServerFrame::CompanionAssociated),
        )
        .await;
    // Release the lease on both paths: a refused association leaves nothing behind, and a
    // lease kept only until grace expiry would be created by every failure.
    session.close().await;
    outcome?;
    println!(
        "companion: association accepted (the inventory is the list: `blehub devices companion`)"
    );
    Ok(())
}

async fn cmd_devices(args: DevicesArgs) -> Result<(), CliError> {
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    let (kind, devices) = client::query_devices(
        &mut session,
        args.kind.into(),
        args.services.clone(),
        operation_timeout(),
    )
    .await?;
    if args.client.json {
        println!("{}", serde_json::json!({"kind": kind, "devices": devices}));
    } else if devices.is_empty() {
        println!("no {kind} devices");
    } else {
        for device in &devices {
            let mut flags = Vec::new();
            if device.connected {
                flags.push("connected");
            }
            if device.bonded {
                flags.push("bonded");
            }
            println!(
                "{} key={} {}",
                device.local_name.as_deref().unwrap_or("(unnamed)"),
                device.key,
                flags.join(" ")
            );
        }
    }
    session.close().await;
    Ok(())
}

#[cfg(unix)]
async fn cmd_adapter(args: AdapterArgs) -> Result<(), CliError> {
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    match args.action {
        AdapterAction::Status => {
            let hello = session.hello();
            if args.client.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "platform": hello.platform,
                        "adapter": hello.adapter,
                    })
                );
            } else {
                println!("adapter: {}", hello.adapter.state);
                println!("platform: {}", hello.platform);
                if let Some(name) = &hello.adapter.name {
                    println!("name: {name}");
                }
                println!("scan authorization: {}", hello.adapter.scan_authorization);
                println!(
                    "connection authorization: {}",
                    hello.adapter.connection_authorization
                );
            }
        }
        AdapterAction::On | AdapterAction::Off => {
            let enabled = matches!(args.action, AdapterAction::On);
            client::set_adapter_enabled(&mut session, enabled, operation_timeout()).await?;
            if args.client.json {
                println!("{}", serde_json::json!({"enabled": enabled}));
            } else {
                println!(
                    "requested radio {} (acceptance, not state)",
                    if enabled { "on" } else { "off" }
                );
            }
        }
    }
    session.close().await;
    Ok(())
}

#[cfg(unix)]
async fn cmd_descriptor(args: DescriptorArgs) -> Result<(), CliError> {
    match args.action {
        DescriptorAction::Read(args) => descriptor_read(args).await,
        DescriptorAction::Write(args) => descriptor_write(args).await,
    }
}

#[cfg(unix)]
async fn descriptor_read(args: DescriptorReadArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, row) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let descriptor = client::find_descriptor(row, &args.descriptor).map_err(CliError::Usage)?;
        let value = client::read_descriptor(
            &mut session,
            &connection,
            &view.session,
            &characteristic,
            &descriptor,
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "descriptor": descriptor,
                    "value": bleng_protocol::base64_encode(&value),
                    "hex": hex_bytes(&value),
                    "text": text_of(&value),
                })
            );
        } else {
            println!("descriptor: {}", args.descriptor);
            print_bytes(&value);
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn descriptor_write(args: DescriptorWriteArgs) -> Result<(), CliError> {
    let value = parse_bytes(&args.value, args.hex)?;
    with_peer!(args.client, args.peer, |session, connection| {
        let view = client::discover_gatt(&mut session, &connection, CLIENT_TIMEOUT).await?;
        let (characteristic, row) = resolve(
            &view.services,
            &args.characteristic,
            args.service.as_deref(),
        )?;
        let descriptor = client::find_descriptor(row, &args.descriptor).map_err(CliError::Usage)?;
        client::write_descriptor(
            &mut session,
            &connection,
            &view.session,
            &characteristic,
            &descriptor,
            &value,
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "session": view.session,
                    "characteristic": characteristic,
                    "descriptor": descriptor,
                    "hex": hex_bytes(&value),
                    "written": true,
                })
            );
        } else {
            println!(
                "wrote descriptor {} ({}): {}",
                args.descriptor,
                view.session,
                hex_bytes(&value)
            );
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_rssi(args: RssiArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let rssi = client::read_rssi(&mut session, &connection, operation_timeout()).await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({"connection": connection, "rssi": rssi})
            );
        } else {
            println!("rssi: {rssi} dBm");
        }
        Ok(())
    })
}

#[cfg(unix)]
fn mtu_text(value: Option<u16>) -> String {
    value.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
}

#[cfg(unix)]
async fn cmd_mtu(args: MtuArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let report = match args.request {
            Some(mtu) => {
                client::request_mtu(&mut session, &connection, mtu, operation_timeout()).await?
            }
            None => client::query_mtu(&mut session, &connection, operation_timeout()).await?,
        };
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "mtu": report.mtu,
                    "max_write_with_response": report.max_write_with_response,
                    "max_write_without_response": report.max_write_without_response,
                })
            );
        } else {
            println!(
                "mtu: {} (write {}/{})",
                mtu_text(report.mtu),
                mtu_text(report.max_write_with_response),
                mtu_text(report.max_write_without_response),
            );
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_priority(args: PriorityArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let accepted = client::set_connection_priority(
            &mut session,
            &connection,
            args.priority.into(),
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({"connection": connection, "priority": accepted})
            );
        } else {
            println!("priority accepted: {accepted} (acceptance, not the resulting mode)");
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_refresh_cache(args: RefreshCacheArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        client::refresh_gatt_cache(&mut session, &connection, operation_timeout()).await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({"connection": connection, "refreshed": true})
            );
        } else {
            println!("gatt cache refresh requested");
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_bond(args: BondArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let state = client::create_bond(
            &mut session,
            &connection,
            args.pin.as_deref(),
            operation_timeout(),
        )
        .await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({"connection": connection, "state": state})
            );
        } else {
            println!("bond: {state}");
        }
        Ok(())
    })
}

#[cfg(unix)]
async fn cmd_unbond(args: UnbondArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let state = client::remove_bond(&mut session, &connection, operation_timeout()).await?;
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({"connection": connection, "state": state})
            );
        } else {
            println!("bond: {state}");
        }
        Ok(())
    })
}
