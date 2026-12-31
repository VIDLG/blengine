//! Process arguments and signal policy stay outside the reusable MCP adapter.

use crate::CliError;
use bleng::BackendChoice;
use bleng_mcp::{Config, McpError, Source};
#[cfg(any(unix, feature = "lab"))]
use std::path::PathBuf;

#[derive(clap::Args)]
pub(super) struct McpArgs {
    /// Local backend: fake (default) or apple (requires an Apple-enabled build).
    #[arg(long, value_parser = BackendChoice::parse)]
    backend: Option<BackendChoice>,
    /// Use only this daemon. Without --allow-service, grant status access only.
    #[cfg(unix)]
    #[arg(long, conflicts_with = "backend", value_name = "SOCKET")]
    daemon_socket: Option<PathBuf>,
    /// Permit scanning and connecting to peers advertising this service, and GATT access within it.
    #[arg(long, value_name = "UUID")]
    allow_service: Option<String>,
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
    let source = Source::Local(args.backend.unwrap_or(BackendChoice::InMemory));
    #[cfg(unix)]
    let source = args.daemon_socket.map(Source::Daemon).unwrap_or(source);
    let config = Config::new(source, args.allow_service, args.allow_write);
    #[cfg(feature = "lab")]
    let config = config.with_lab(
        args.lab_catalog,
        args.lab_root,
        args.evidence,
        args.offline_tests,
    );
    bleng_mcp::serve_stdio(config, crate::signal::shutdown_signal())
        .await
        .map_err(|error| match error {
            McpError::Usage(message) => CliError::Usage(message),
            McpError::Serve(message) => CliError::Serve(message),
        })
}
