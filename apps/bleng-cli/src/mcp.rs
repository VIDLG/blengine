//! Process arguments and signal policy stay outside the reusable MCP adapter.

use crate::CliError;
use bleng::BackendChoice;
use bleng_mcp::{Config, McpError, Source};
#[cfg(any(unix, feature = "lab"))]
use std::path::PathBuf;

#[derive(clap::Args)]
pub(super) struct McpArgs {
    /// Local backend: apple (default) or fake (explicit offline simulation).
    #[arg(long, value_parser = BackendChoice::parse)]
    backend: Option<BackendChoice>,
    /// Use only this existing daemon. Does not implicitly grant scan or device access.
    #[cfg(unix)]
    #[arg(long, conflicts_with = "backend", value_name = "SOCKET")]
    daemon_socket: Option<PathBuf>,
    /// Permit a bounded scan without granting connections. A service grant implies scanning.
    #[arg(long)]
    allow_scan: bool,
    /// Permit scanning and connecting to peers advertising this service, and GATT access within it.
    #[arg(long, value_name = "UUID")]
    allow_service: Option<String>,
    /// Permit subscription changes (CCCD); requires --allow-service outside local fake.
    #[arg(long)]
    allow_subscribe: bool,
    /// Expose acknowledged characteristic writes (also requires --allow-service outside fake).
    #[arg(long)]
    allow_write: bool,
    /// Expose the embedded test scene and profile catalogs without running tests.
    #[cfg(feature = "lab")]
    #[arg(long)]
    lab_catalog: bool,
    /// Trusted BLEngine checkout for optional verifier/test commands (requires prepared Pixi).
    #[cfg(feature = "lab")]
    #[arg(long, value_name = "DIR")]
    lab_root: Option<PathBuf>,
    /// Expose this sealed run under a unique alias. Repeat for comparisons.
    #[cfg(feature = "lab")]
    #[arg(long, requires = "lab_root", value_name = "ALIAS=DIR")]
    evidence: Vec<String>,
    /// Permit one allowlisted offline test job at a time. Never runs real RF.
    #[cfg(feature = "lab")]
    #[arg(long, requires = "lab_root")]
    offline_tests: bool,
}

pub(super) async fn run(args: McpArgs) -> Result<(), CliError> {
    let source = Source::Local(args.backend.unwrap_or(BackendChoice::Apple));
    #[cfg(unix)]
    let source = args.daemon_socket.map(Source::Daemon).unwrap_or(source);
    let config = Config::new(source)
        .allow_service(args.allow_service)
        .allow_scan(args.allow_scan)
        .allow_subscribe(args.allow_subscribe)
        .allow_write(args.allow_write);
    let shutdown = crate::signal::shutdown_signal();
    #[cfg(feature = "lab")]
    let server = bleng_dev_mcp::serve_stdio(
        config,
        shutdown,
        args.lab_catalog,
        args.lab_root,
        args.evidence,
        args.offline_tests,
    );
    #[cfg(not(feature = "lab"))]
    let server = bleng_mcp::serve_stdio(config, shutdown);
    server.await.map_err(|error| match error {
        McpError::Usage(message) => CliError::Usage(message),
        McpError::Serve(message) => CliError::Serve(message),
    })
}
