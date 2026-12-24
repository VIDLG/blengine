//! Unix-only daemon-client and macOS launchd-agent subcommands.
//!
//! Every subcommand here talks to an already-running `bleng-desktop serve` daemon over its
//! Unix domain socket (one lease, one bounded flow, clean disconnect) or writes the macOS
//! launchd plist declaration.

use std::path::PathBuf;
use std::time::Duration;

use bleng::BackendChoice;
use bleng_server::serve;
use bleng_wire::{
    ClientRequest, CodedPhyOption, ConnectionPriority, DeviceQueryKind, GattCharacteristic,
    GattService, NotificationModeRequest, PhyMask, PhyPreference, ScanFilters, ServerFrame,
    WriteType,
};
use clap::{Args, Subcommand, ValueEnum};

use crate::agent;
use crate::client::{
    self, CharacteristicTarget, ClientError, PeerSelector, Session, SubscriptionEvent,
};
use crate::{
    CliError, DEFAULT_SCAN_SECS, OPERATION_TIMEOUT_MS, checked_deadline, default_socket_path,
};

const BOND_TIMEOUT_MS: u64 = 60_000;
/// The client must outwait the daemon's own operation terminal: a wait of exactly the same
/// length races it and reports a client-side timeout instead of the daemon's real answer.
const CLIENT_OPERATION_TIMEOUT_MS: u64 = OPERATION_TIMEOUT_MS + 5_000;
const CLIENT_BOND_TIMEOUT_MS: u64 = BOND_TIMEOUT_MS + 5_000;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

fn operation_timeout() -> Duration {
    Duration::from_millis(CLIENT_OPERATION_TIMEOUT_MS)
}

fn bond_timeout() -> Duration {
    Duration::from_millis(CLIENT_BOND_TIMEOUT_MS)
}

#[derive(Subcommand)]
pub(crate) enum UnixCommand {
    /// List advertisements as a running daemon reports them (daemon client)
    Discover(DiscoverArgs),
    /// Connect, discover GATT and print the tree (daemon client)
    Gatt(GattArgs),
    /// Connect, read one characteristic, print the value (daemon client)
    Read(ReadArgs),
    /// Connect, write one characteristic (daemon client)
    Write(WriteArgs),
    /// Connect, subscribe and print notifications (daemon client)
    Subscribe(SubscribeArgs),
    /// Query the daemon's device inventory
    Devices(DevicesArgs),
    /// Read the adapter snapshot (daemon client)
    Adapter(AdapterArgs),
    /// Connect and read or write one descriptor (daemon client)
    Descriptor(DescriptorArgs),
    /// Connect and read the connected RSSI (daemon client)
    Rssi(RssiArgs),
    /// Read the link's MTU facts, or request a larger one (daemon client)
    Mtu(MtuArgs),
    /// Read the link's active TX/RX PHY, or request a preferred PHY (daemon client)
    Phy(PhyArgs),
    /// Ask for a connection priority; the answer is acceptance, not the mode
    Priority(PriorityArgs),
    /// Ask the platform to drop its cached GATT database for this link
    RefreshCache(RefreshCacheArgs),
    /// Create a bond (the terminal state comes from the platform)
    Bond(BondArgs),
    /// Remove a bond
    Unbond(UnbondArgs),
    /// Manage the macOS launchd agent that owns the daemon (writes the plist only)
    Agent(AgentArgs),
}

pub(crate) async fn run(command: UnixCommand) -> Result<(), CliError> {
    match command {
        UnixCommand::Discover(args) => cmd_discover(args).await,
        UnixCommand::Gatt(args) => cmd_gatt(args).await,
        UnixCommand::Read(args) => cmd_read(args).await,
        UnixCommand::Write(args) => cmd_write(args).await,
        UnixCommand::Subscribe(args) => cmd_subscribe(args).await,
        UnixCommand::Devices(args) => cmd_devices(args).await,
        UnixCommand::Adapter(args) => cmd_adapter(args).await,
        UnixCommand::Descriptor(args) => cmd_descriptor(args).await,
        UnixCommand::Rssi(args) => cmd_rssi(args).await,
        UnixCommand::Mtu(args) => cmd_mtu(args).await,
        UnixCommand::Phy(args) => cmd_phy(args).await,
        UnixCommand::Priority(args) => cmd_priority(args).await,
        UnixCommand::RefreshCache(args) => cmd_refresh_cache(args).await,
        UnixCommand::Bond(args) => cmd_bond(args).await,
        UnixCommand::Unbond(args) => cmd_unbond(args).await,
        UnixCommand::Agent(args) => cmd_agent(args).await,
    }
}

pub(crate) async fn cmd_status(socket: PathBuf) -> Result<(), CliError> {
    let report = client::status(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    println!("client id: {}", report.client_id);
    println!("platform: {}", report.platform);
    println!("adapter: {}", report.adapter.state);
    println!("contract version: {}", report.contract_version);
    match report.scan_session {
        Some(session) => println!("scan: active (session {session})"),
        None => println!("scan: idle"),
    }
    Ok(())
}

/// Scan a running daemon's radio through the same protocol every other client uses.
///
/// The filters are forwarded to the platform's scan predicate: the daemon (and the
/// backend under it) decides what is reported, so a filtered run is not a truncation
/// of an unfiltered stream.
#[derive(Args)]
pub(crate) struct DiscoverArgs {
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
#[derive(Args)]
pub(crate) struct ClientArgs {
    /// Unix domain socket of the running daemon
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Emit one JSON object per frame
    #[arg(long)]
    json: bool,
}

/// How the caller names the peer it wants.
#[derive(Args)]
struct PeerArgs {
    /// Peripheral ID from `bleng-desktop discover --json` on the same daemon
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

impl PeerArgs {
    fn selector(&self) -> PeerSelector {
        PeerSelector {
            peripheral: self.peripheral.clone(),
            name: self.name.clone(),
            scan_timeout: Duration::from_secs(self.scan_timeout),
        }
    }
}

#[derive(Args)]
pub(crate) struct GattArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct ReadArgs {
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum WriteKind {
    WithResponse,
    WithoutResponse,
}

impl From<WriteKind> for WriteType {
    fn from(value: WriteKind) -> Self {
        match value {
            WriteKind::WithResponse => Self::WithResponse,
            WriteKind::WithoutResponse => Self::WithoutResponse,
        }
    }
}

#[derive(Args)]
pub(crate) struct WriteArgs {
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SubscriptionMode {
    Default,
    Notification,
    Indication,
}

impl From<SubscriptionMode> for NotificationModeRequest {
    fn from(value: SubscriptionMode) -> Self {
        match value {
            SubscriptionMode::Default => Self::PlatformDefault,
            SubscriptionMode::Notification => Self::RequireNotification,
            SubscriptionMode::Indication => Self::RequireIndication,
        }
    }
}

#[derive(Args)]
pub(crate) struct SubscribeArgs {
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum InventoryKind {
    Connected,
    Bonded,
    Companion,
}

impl From<InventoryKind> for DeviceQueryKind {
    fn from(value: InventoryKind) -> Self {
        match value {
            InventoryKind::Connected => Self::Connected,
            InventoryKind::Bonded => Self::Bonded,
            InventoryKind::Companion => Self::Companion,
        }
    }
}

#[derive(Args)]
pub(crate) struct DevicesArgs {
    #[command(flatten)]
    client: ClientArgs,
    /// Which inventory to ask for
    #[arg(value_enum, default_value_t = InventoryKind::Connected)]
    kind: InventoryKind,
    /// Service UUID the platform must filter on (Apple requires at least one)
    #[arg(long = "service")]
    services: Vec<String>,
}

#[derive(Args)]
pub(crate) struct AdapterArgs {
    #[command(flatten)]
    client: ClientArgs,
}

#[derive(Args)]
pub(crate) struct DescriptorArgs {
    #[command(subcommand)]
    action: DescriptorAction,
}

#[derive(Subcommand)]
enum DescriptorAction {
    /// Connect, discover and read one descriptor (daemon client)
    Read(DescriptorReadArgs),
    /// Connect, discover and write one descriptor (daemon client)
    Write(DescriptorWriteArgs),
}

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

#[derive(Args)]
pub(crate) struct RssiArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct MtuArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Request a larger MTU instead of reading the current facts
    #[arg(long)]
    request: Option<u16>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum PhyChoice {
    #[value(name = "1m")]
    Le1m,
    #[value(name = "2m")]
    Le2m,
    #[value(name = "coded-s2")]
    CodedS2,
    #[value(name = "coded-s8")]
    CodedS8,
}

impl From<PhyChoice> for PhyPreference {
    fn from(value: PhyChoice) -> Self {
        match value {
            PhyChoice::Le1m => Self {
                tx: PhyMask::le_1m(),
                rx: PhyMask::le_1m(),
                coded_option: CodedPhyOption::NoPreferred,
            },
            PhyChoice::Le2m => Self::le_2m(),
            PhyChoice::CodedS2 => Self::le_coded(CodedPhyOption::S2),
            PhyChoice::CodedS8 => Self::le_coded(CodedPhyOption::S8),
        }
    }
}

#[derive(Args)]
pub(crate) struct PhyArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Request a preferred PHY instead of reading the active PHY
    #[arg(long, value_enum)]
    request: Option<PhyChoice>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum PriorityKind {
    Low,
    Balanced,
    High,
}

impl From<PriorityKind> for ConnectionPriority {
    fn from(value: PriorityKind) -> Self {
        match value {
            PriorityKind::Low => Self::LowPower,
            PriorityKind::Balanced => Self::Balanced,
            PriorityKind::High => Self::High,
        }
    }
}

#[derive(Args)]
pub(crate) struct PriorityArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Requested connection priority
    #[arg(value_enum)]
    priority: PriorityKind,
}

#[derive(Args)]
pub(crate) struct RefreshCacheArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct BondArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
    /// Optional PIN for a legacy pairing flow
    #[arg(long)]
    pin: Option<String>,
}

#[derive(Args)]
pub(crate) struct UnbondArgs {
    #[command(flatten)]
    client: ClientArgs,
    #[command(flatten)]
    peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct AgentArgs {
    #[command(subcommand)]
    action: AgentAction,
}

#[derive(Subcommand)]
enum AgentAction {
    /// Write the launchd plist (does not load it; prints the command a person runs)
    Install(AgentInstallArgs),
    /// Report the plist and whether a daemon answers on its socket
    Status(AgentStatusArgs),
    /// Remove the plist (a running daemon is left alone)
    Uninstall(AgentUninstallArgs),
}

#[derive(Args)]
struct AgentInstallArgs {
    /// Backend the agent's daemon serves; recorded in the plist, not read at run time
    #[arg(long, value_parser = BackendChoice::parse, default_value = "apple")]
    backend: BackendChoice,
    /// Socket the agent's daemon owns
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Directory to write the plist into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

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

#[derive(Args)]
struct AgentUninstallArgs {
    /// Directory the plist was written into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// Lists what the running daemon's radio reports, with the same filters a browser or
/// editor plugin sends. The daemon owns the BLE engine.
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
    if args.timeout == 0 {
        return Err(CliError::Usage(
            "--timeout must be at least 1 second".to_owned(),
        ));
    }
    let window = Duration::from_secs(args.timeout);
    let budget = window.checked_add(Duration::from_secs(5)).ok_or_else(|| {
        CliError::Usage(format!(
            "--timeout duration {}s is out of range",
            args.timeout
        ))
    })?;
    let deadline = tokio::time::Instant::now()
        .checked_add(budget)
        .ok_or_else(|| {
            CliError::Usage(format!(
                "--timeout duration {}s is out of range",
                args.timeout
            ))
        })?;
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    if let Err(error) = session
        .send(ClientRequest::ScanStart {
            millis: Some(args.timeout.saturating_mul(1000)),
            filters,
        })
        .await
    {
        session.close().await;
        return Err(error.into());
    }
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
                ..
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
            Ok(ServerFrame::Adapter { .. } | ServerFrame::GattInvalidated { .. }) => {}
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

/// The agent's declaration, resolved from the flags and the user's home.
fn agent_plan(
    program: PathBuf,
    backend: BackendChoice,
    socket: Option<PathBuf>,
    directory: Option<PathBuf>,
) -> Result<agent::AgentPlan, CliError> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| CliError::Serve("HOME is not set; cannot locate ~/Library".to_owned()))?;
    let mut plan = agent::AgentPlan::for_home(&home, program, backend.label().to_owned());
    if let Some(directory) = directory {
        plan.plist_path = directory.join(format!("{}.plist", agent::LABEL));
    }
    if let Some(socket) = socket {
        plan.socket = socket;
    }
    Ok(plan)
}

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
                 grant does not carry over to a launchd job. Answer the prompt (or add \
                 `bleng-desktop` in System Settings → Privacy & Security → Bluetooth); until \
                 then the job fails \
                 closed and launchd retries it."
            );
            Ok(())
        }
        AgentAction::Status(args) => {
            let program =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bleng-desktop"));
            let program = std::fs::canonicalize(&program).unwrap_or(program);
            let plan = agent_plan(
                program,
                BackendChoice::InMemory,
                args.socket,
                args.directory,
            )?;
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
            let plan = agent_plan(program, BackendChoice::InMemory, None, args.directory)?;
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

/// Open one lease, resolve the peer and connect.
async fn connect_for(args: &ClientArgs, peer: &PeerArgs) -> Result<(Session, String), CliError> {
    let socket = args.socket.clone().unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    let peripheral = match client::resolve_peer(&mut session, &peer.selector()).await {
        Ok(peripheral) => peripheral,
        Err(error) => {
            session.close().await;
            return Err(error.into());
        }
    };
    if !args.json {
        println!("peer: {peripheral}");
    }
    let connection =
        match client::connect_peer(&mut session, &peripheral, peer.auto_connect, CLIENT_TIMEOUT)
            .await
        {
            Ok(connection) => connection,
            Err(error) => {
                session.close().await;
                return Err(error.into());
            }
        };
    if !args.json {
        println!("connection: {connection}");
    }
    Ok((session, connection))
}

/// Disconnect and leave the lease; the work is already done either way.
async fn release(mut session: Session, connection: &str) {
    let _ = client::disconnect_peer(&mut session, connection, CLIENT_TIMEOUT).await;
    session.close().await;
}

/// Run one operation against a fresh lease and release the connection whether it succeeded
/// or not. A failed command must not leave the link up until the daemon's grace expires: that
/// window is what made the next scan miss the peer's resumed advertisement.
macro_rules! with_peer {
    ($args:expr, $peer:expr, |$session:ident, $connection:ident| $body:block) => {{
        let (mut $session, $connection) = connect_for(&$args, &$peer).await?;
        let outcome = async $body.await;
        release($session, &$connection).await;
        outcome
    }};
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_of(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then(|| text.to_owned())
}

fn print_bytes(bytes: &[u8]) {
    match text_of(bytes) {
        Some(text) => println!("value: {text:?} ({})", hex_bytes(bytes)),
        None => println!("value: {}", hex_bytes(bytes)),
    }
}

fn properties_text(properties: &bleng_wire::CharacteristicProperties) -> String {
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

fn resolve<'a>(
    services: &'a [GattService],
    uuid: &str,
    service: Option<&str>,
) -> Result<(String, &'a GattCharacteristic), CliError> {
    client::find_characteristic(services, uuid, service)
        .map_err(|message| CliError::Usage(message.to_owned()))
}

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
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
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
                    "value": bleng_wire::base64_encode(&value),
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

fn parse_value(args: &WriteArgs) -> Result<Vec<u8>, CliError> {
    parse_bytes(&args.value, args.hex)
}

/// UTF-8 text unless `hex`, in which case spaces/colons/dashes are ignored between bytes.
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
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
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
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
            args.mode.into(),
            operation_timeout(),
        )
        .await?;
        if !args.client.json {
            println!("subscribed: {subscription}");
        }
        let deadline = checked_deadline(args.timeout, "--timeout")?;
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
                                "value": bleng_wire::base64_encode(&value),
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

async fn cmd_devices(args: DevicesArgs) -> Result<(), CliError> {
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let mut session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
    let result = client::query_devices(
        &mut session,
        args.kind.into(),
        args.services.clone(),
        operation_timeout(),
    )
    .await;
    session.close().await;
    let (kind, devices) = result?;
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
    Ok(())
}

async fn cmd_adapter(args: AdapterArgs) -> Result<(), CliError> {
    let socket = args
        .client
        .socket
        .clone()
        .unwrap_or_else(default_socket_path);
    let session = Session::open(&socket)
        .await
        .map_err(|error| CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")))?;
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
    session.close().await;
    Ok(())
}

async fn cmd_descriptor(args: DescriptorArgs) -> Result<(), CliError> {
    match args.action {
        DescriptorAction::Read(args) => descriptor_read(args).await,
        DescriptorAction::Write(args) => descriptor_write(args).await,
    }
}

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
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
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
                    "value": bleng_wire::base64_encode(&value),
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
            CharacteristicTarget {
                connection: &connection,
                gatt_session: &view.session,
                characteristic: &characteristic,
            },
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

fn mtu_text(value: Option<u16>) -> String {
    value.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
}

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
                    "maximum_write_with_response": report.maximum_write_with_response,
                    "maximum_write_without_response": report.maximum_write_without_response,
                })
            );
        } else {
            println!(
                "mtu: {} (write {}/{})",
                mtu_text(report.mtu),
                mtu_text(report.maximum_write_with_response),
                mtu_text(report.maximum_write_without_response),
            );
        }
        Ok(())
    })
}

async fn cmd_phy(args: PhyArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let info = match args.request {
            Some(choice) => {
                client::request_phy(
                    &mut session,
                    &connection,
                    choice.into(),
                    operation_timeout(),
                )
                .await?
            }
            None => client::query_phy(&mut session, &connection, operation_timeout()).await?,
        };
        if args.client.json {
            println!(
                "{}",
                serde_json::json!({
                    "connection": connection,
                    "txPhy": info.tx_phy,
                    "rxPhy": info.rx_phy,
                })
            );
        } else {
            println!("phy: tx {} / rx {}", info.tx_phy, info.rx_phy);
        }
        Ok(())
    })
}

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

async fn cmd_bond(args: BondArgs) -> Result<(), CliError> {
    with_peer!(args.client, args.peer, |session, connection| {
        let state = client::create_bond(
            &mut session,
            &connection,
            args.pin.as_deref(),
            bond_timeout(),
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
