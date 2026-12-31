//! First-party `bleng-desktop` CLI/server.
//!
//! One binary: one-shot commands, the `serve` daemon and the `mcp` stdio adapter.
//! MCP and the daemon use different protocols; both reuse the same engine API.
//!
//! The app-facing surface is `bleng::Bleng`; this binary never touches
//! `BackendGate` or the UniFFI layer directly. `status` is a pure front end: it talks to
//! a running daemon over its socket without opening a second engine.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bleng::lanes::{LaneSubmissionError, ScanEvent};
use bleng::{BackendChoice, Bleng, BlengError, ProviderError};
use bleng_core::{
    AdapterSnapshot, AdvertisementObservation, BackendCapabilities, BackendError, BluetoothUuid,
    Platform, ScanOptions,
};
use bleng_server::serve::{self, OwnerSource};
use clap::{Args, CommandFactory, Parser, Subcommand};

#[cfg(unix)]
mod agent;
#[cfg(unix)]
use bleng_client as client;
mod mcp;
mod signal;
#[cfg(unix)]
mod unix_cli;

/// The dashboard this front end embeds: `build.rs` generates the table from
/// `frontends/dashboard/dist`. The library keeps no UI of its own.
mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

pub(crate) const OPERATION_TIMEOUT_MS: u64 = serve::DEFAULT_OPERATION_TIMEOUT_MS;
pub(crate) const DEFAULT_SCAN_SECS: u64 = 5;
const DEFAULT_GRACE_MS: u64 = 15_000;

#[derive(Parser)]
#[command(
    name = "bleng-desktop",
    about = "BLEngine desktop CLI, daemon and MCP server (macOS-first)",
    long_about = "`scan` and `doctor` open their own BLE engine. The `serve` daemon shares one \
                  engine with local clients such as `discover` and `gatt`.

Carriers: a Unix domain socket (default), stdin/stdout for editor plugins, and a \
loopback dashboard + WebSocket for browsers. Every carrier speaks the same typed \
protocol, so a client can move between them and reattach.

`mcp` speaks MCP over stdio instead of the daemon protocol.

`fake` is a development backend: it never touches a radio and is not RF evidence.",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Scan locally for a bounded window and print advertisements
    Scan(ScanArgs),
    /// Print local backend capabilities and the adapter snapshot
    Doctor(DoctorArgs),
    /// Ask a running daemon for its state
    Status(StatusArgs),
    /// Share one BLE engine with local clients
    Serve(ServeArgs),
    /// Serve a BLE session over Model Context Protocol stdio (fake by default)
    Mcp(mcp::McpArgs),
    #[cfg(unix)]
    #[command(flatten)]
    Unix(unix_cli::UnixCommand),
    /// Print this message
    Help,
}

#[derive(Args)]
struct ScanArgs {
    #[arg(long, value_parser = BackendChoice::parse, default_value = "apple")]
    backend: BackendChoice,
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
        options
            .validated()
            .map_err(|error| CliError::Usage(error.to_string()))
    }
}

#[derive(Args)]
struct DoctorArgs {
    #[arg(long, value_parser = BackendChoice::parse, default_value = "apple")]
    backend: BackendChoice,
    /// Emit one JSON diagnostic with checked cleanup counts
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct StatusArgs {
    /// Unix domain socket of the running daemon
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Emit one JSON diagnostic without names or identifiers
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ServeArgs {
    #[arg(long, value_parser = BackendChoice::parse, default_value = "apple")]
    backend: BackendChoice,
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

fn main() -> ExitCode {
    // Usage errors are clap's: they exit 2 with the generated help.
    let cli = Cli::parse();
    let mcp = matches!(cli.command, Command::Mcp(_));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("start Tokio runtime");
    let result = runtime.block_on(run(cli.command));
    if mcp {
        // After checked MCP cleanup, a blocking stdin read on macOS can still
        // wait indefinitely for a parent that sent SIGTERM but kept stdin open.
        runtime.shutdown_timeout(Duration::from_secs(1));
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("bleng-desktop: {message}");
            ExitCode::from(2)
        }
        Err(CliError::Engine(message))
        | Err(CliError::Serve(message))
        | Err(CliError::Client(message)) => {
            eprintln!("bleng-desktop: {message}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
pub(crate) enum CliError {
    Usage(String),
    Engine(String),
    Serve(String),
    Client(String),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message)
            | Self::Engine(message)
            | Self::Serve(message)
            | Self::Client(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<ProviderError> for CliError {
    fn from(error: ProviderError) -> Self {
        Self::Engine(error.to_string())
    }
}

impl From<BlengError> for CliError {
    fn from(error: BlengError) -> Self {
        Self::Engine(format!("Bleng: {error}"))
    }
}

impl From<LaneSubmissionError> for CliError {
    fn from(error: LaneSubmissionError) -> Self {
        Self::Engine(format!("lane submission: {error}"))
    }
}

#[cfg(unix)]
impl From<client::ClientError> for CliError {
    fn from(error: client::ClientError) -> Self {
        Self::Client(error.to_string())
    }
}

async fn run(command: Command) -> Result<(), CliError> {
    match command {
        Command::Scan(args) => cmd_scan(args).await,
        Command::Doctor(args) => cmd_doctor(args).await,
        Command::Status(args) => cmd_status(args).await,
        Command::Serve(args) => cmd_serve(args).await,
        Command::Mcp(args) => mcp::run(args).await,
        #[cfg(unix)]
        Command::Unix(command) => unix_cli::run(command).await,
        Command::Help => {
            Cli::command().print_long_help().ok();
            println!();
            Ok(())
        }
    }
}

async fn assemble_bleng(
    choice: BackendChoice,
) -> Result<(std::sync::Arc<Bleng>, BackendCapabilities), CliError> {
    let backend = bleng::provider::backend(choice)?;
    let (bleng, _) = Bleng::open(backend, Duration::from_secs(10)).await?;
    let Some(capabilities) = bleng.capabilities() else {
        bleng.shutdown_checked().await?;
        return Err(CliError::Engine(
            BackendError::BackendAssembly {
                detail: "an opened owner reported no backend capabilities".to_owned(),
            }
            .to_string(),
        ));
    };
    Ok((bleng, capabilities))
}

async fn cmd_scan(args: ScanArgs) -> Result<(), CliError> {
    let options = args.scan_options()?;
    let _ = checked_deadline(args.timeout, "--timeout")?;
    let (bleng, capabilities) = assemble_bleng(args.backend).await?;
    print_engine_banner(&bleng, &capabilities, args.json);
    let result = scan_once(
        &bleng,
        args.timeout,
        options,
        |session| {
            if !args.json {
                println!("scan started (session {session})");
            }
        },
        |advertisement| print_advertisement(advertisement, args.json),
    )
    .await;
    match (result, bleng.shutdown_checked().await) {
        (result, Ok(resources)) => {
            if !args.json {
                println!("cleanup: {resources:?}");
            }
            result
        }
        (Ok(()), Err(cleanup)) => Err(cleanup.into()),
        (Err(error), Err(cleanup)) => Err(CliError::Engine(format!(
            "{error}, shutdown failed: {cleanup}"
        ))),
    }
}

pub(crate) fn checked_deadline(secs: u64, flag: &str) -> Result<tokio::time::Instant, CliError> {
    tokio::time::Instant::now()
        .checked_add(Duration::from_secs(secs))
        .ok_or_else(|| CliError::Usage(format!("{flag} duration {secs}s is out of range")))
}

async fn scan_once(
    bleng: &Bleng,
    seconds: u64,
    options: ScanOptions,
    started: impl FnOnce(u64),
    mut observe: impl FnMut(&AdvertisementObservation),
) -> Result<(), CliError> {
    let deadline = checked_deadline(seconds, "--timeout")?;
    let scan = bleng.begin_scan_lane(options)?;
    let session = scan.operation.wait(OPERATION_TIMEOUT_MS).await?;
    started(session.value);

    let mut stopped = false;
    let mut passive_stop_error: Option<String> = None;
    let mut delivery_error: Option<String> = None;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline - now;
        match tokio::time::timeout(remaining, scan.delivery.next_event()).await {
            Ok(Ok(ScanEvent::Advertisement { advertisement })) => {
                observe(&advertisement);
            }
            Ok(Ok(ScanEvent::Started { .. })) => {}
            Ok(Ok(ScanEvent::Stopped { result, .. })) => {
                stopped = true;
                if let bleng_core::ScanStopResult::Err { error } = result {
                    passive_stop_error = Some(error.to_string());
                }
                break;
            }
            Ok(Err(error)) => {
                delivery_error = Some(format!("scan delivery: {error}"));
                break;
            }
            Err(_) => break,
        }
    }

    if !stopped && passive_stop_error.is_none() {
        let stop_result = bleng.begin_stop_scan(session).map_err(CliError::from);
        match stop_result {
            Ok(stop_op) => {
                if let Err(err) = stop_op.wait(OPERATION_TIMEOUT_MS).await
                    && delivery_error.is_none()
                {
                    return Err(err.into());
                }
            }
            Err(err) if delivery_error.is_none() => return Err(err),
            Err(_) => {}
        }
    }
    if let Some(error) = delivery_error {
        return Err(CliError::Engine(error));
    }
    if let Some(error) = passive_stop_error {
        return Err(CliError::Engine(error));
    }
    Ok(())
}

/// Allowlist diagnostic fields: the full adapter snapshot includes a local name.
fn diagnostic_json(
    backend: Option<BackendChoice>,
    platform: Platform,
    contract_version: u32,
    adapter: &AdapterSnapshot,
) -> serde_json::Value {
    serde_json::json!({
        "backend": backend.map(BackendChoice::label),
        "platform": platform,
        "contractVersion": contract_version,
        "adapter": {
            "state": adapter.state,
            "scanAuthorization": adapter.scan_authorization,
            "connectionAuthorization": adapter.connection_authorization,
        },
    })
}

async fn cmd_doctor(args: DoctorArgs) -> Result<(), CliError> {
    let (bleng, capabilities) = assemble_bleng(args.backend).await?;
    let snapshot = bleng.adapter_snapshot();
    if !args.json {
        println!("backend: {}", args.backend.label());
        println!("platform: {:?}", capabilities.platform);
        println!("contract version: {}", capabilities.contract_version);
        println!("adapter state: {:?}", snapshot.state);
        println!("scan authorization: {:?}", snapshot.scan_authorization);
        println!(
            "connection authorization: {:?}",
            snapshot.connection_authorization
        );
        println!("adapter name: {:?}", snapshot.name);
    }

    let resources = bleng.shutdown_checked().await?;
    if args.json {
        let mut report = diagnostic_json(
            Some(args.backend),
            capabilities.platform,
            capabilities.contract_version,
            &snapshot,
        );
        report["cleanup"] = serde_json::json!(resources);
        println!("{report}");
    } else {
        println!("cleanup: {resources:?}");
    }
    Ok(())
}

async fn cmd_status(args: StatusArgs) -> Result<(), CliError> {
    let socket = args.socket.unwrap_or_else(default_socket_path);
    #[cfg(unix)]
    {
        unix_cli::cmd_status(socket, args.json).await
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, args.json);
        Err(CliError::Serve(
            "`status` requires a Unix domain socket (Unix only)".to_owned(),
        ))
    }
}

fn resolve_http_options(
    args: &ServeArgs,
    socket_path: &std::path::Path,
) -> Option<serve::HttpOptions> {
    args.http.map(|addr| {
        let token_file = args.token_file.clone().or_else(|| {
            (!args.no_socket).then(|| {
                let mut name = socket_path.to_path_buf().into_os_string();
                name.push(".token");
                PathBuf::from(name)
            })
        });
        serve::HttpOptions { addr, token_file }
    })
}

async fn cmd_serve(args: ServeArgs) -> Result<(), CliError> {
    if !args.stdio && !args.once {
        if args.no_socket && args.http.is_none() {
            return Err(CliError::Usage(
                "no carrier enabled: pass --http or omit --no-socket".to_owned(),
            ));
        }
        if let Some(addr) = args.http
            && !addr.ip().is_loopback()
        {
            return Err(CliError::Usage(format!(
                "--http requires a loopback address, got {addr}"
            )));
        }
    }
    let socket_path = args.socket.clone().unwrap_or_else(default_socket_path);
    let options = serve::ServeOptions {
        grace: Duration::from_millis(args.grace_ms),
        queue_capacity: 256,
        verbose: args.verbose,
    };

    if args.stdio {
        // Frames go to stdout; diagnostics stay on stderr.
        serve::serve_stdio(OwnerSource::Production(args.backend), options)
            .await
            .map_err(|error| CliError::Serve(error.to_string()))?;
        return Ok(());
    }
    if args.once {
        #[cfg(unix)]
        {
            serve::serve_once_with_shutdown(
                OwnerSource::Production(args.backend),
                &socket_path,
                options,
                signal::shutdown_signal(),
            )
            .await
            .map_err(|error| CliError::Serve(error.to_string()))?;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            return Err(CliError::Serve(
                "`--once` requires a Unix domain socket (Unix only)".to_owned(),
            ));
        }
    }

    let http = resolve_http_options(&args, &socket_path);
    let socket = if args.no_socket {
        None
    } else {
        Some(socket_path.as_path())
    };
    serve::serve_config_with_ready_and_shutdown(
        OwnerSource::Production(args.backend),
        socket,
        http,
        options,
        Some(serve::DashboardAssets {
            index: assets::index,
            lookup: assets::lookup,
        }),
        |announcement| {
            if let Some(uds) = announcement.uds {
                println!("serve: uds on {}", uds.display());
            }
            if let Some(file) = announcement.token_file {
                println!("serve: token file {} (0600)", file.display());
            }
            if let Some(origin) = announcement.http_origin {
                println!("serve: http on {origin}");
            }
            if let Some(open_url) = announcement.http_open_url {
                println!("serve: open {open_url}");
            }
        },
        signal::shutdown_signal(),
    )
    .await
    .map_err(|error| CliError::Serve(error.to_string()))?;
    Ok(())
}

pub(crate) fn default_socket_path() -> PathBuf {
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

fn print_engine_banner(bleng: &Bleng, capabilities: &BackendCapabilities, json: bool) {
    if json {
        return;
    }
    let snapshot = bleng.adapter_snapshot();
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
        let services: Vec<&str> = advertisement
            .advertised_services
            .iter()
            .map(|uuid| uuid.value.as_str())
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "peripheral": advertisement.peripheral_id.value.to_string(),
                "name": advertisement.local_name,
                "rssi": advertisement.rssi,
                "services": services,
            })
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

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
