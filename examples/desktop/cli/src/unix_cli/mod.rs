//! Unix-only daemon-client subcommands.
//!
//! Every subcommand here talks to an already-running `bleng-desktop serve` daemon over its
//! Unix domain socket (one lease, one bounded flow, clean disconnect), or delegates macOS
//! launchd plist commands to `crate::agent`.

use std::path::PathBuf;
use std::time::Duration;

use bleng_server::serve;

use crate::agent;
use crate::client::{self, Session};
use crate::{CliError, OPERATION_TIMEOUT_MS, default_socket_path, diagnostic_json};

mod args;
mod gatt;
mod link;

pub(crate) use args::UnixCommand;
use args::{ClientArgs, PeerArgs};

/// The client must outwait the daemon's own operation terminal: a wait of exactly the same
/// length races it and reports a client-side timeout instead of the daemon's real answer.
const CLIENT_OPERATION_TIMEOUT_MS: u64 = OPERATION_TIMEOUT_MS + 5_000;
const CLIENT_BOND_TIMEOUT_MS: u64 = serve::DEFAULT_BOND_TIMEOUT_MS + 5_000;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

fn operation_timeout() -> Duration {
    Duration::from_millis(CLIENT_OPERATION_TIMEOUT_MS)
}

fn bond_timeout() -> Duration {
    Duration::from_millis(CLIENT_BOND_TIMEOUT_MS)
}

pub(crate) async fn run(command: UnixCommand) -> Result<(), CliError> {
    match command {
        UnixCommand::Discover(args) => link::cmd_discover(args).await,
        UnixCommand::Gatt(args) => gatt::cmd_gatt(args).await,
        UnixCommand::Read(args) => gatt::cmd_read(args).await,
        UnixCommand::Write(args) => gatt::cmd_write(args).await,
        UnixCommand::Subscribe(args) => gatt::cmd_subscribe(args).await,
        UnixCommand::Devices(args) => link::cmd_devices(args).await,
        UnixCommand::Adapter(args) => link::cmd_adapter(args).await,
        UnixCommand::Descriptor(args) => gatt::cmd_descriptor(args).await,
        UnixCommand::Rssi(args) => link::cmd_rssi(args).await,
        UnixCommand::Mtu(args) => link::cmd_mtu(args).await,
        UnixCommand::Phy(args) => link::cmd_phy(args).await,
        UnixCommand::Priority(args) => link::cmd_priority(args).await,
        UnixCommand::RefreshCache(args) => link::cmd_refresh_cache(args).await,
        UnixCommand::Bond(args) => link::cmd_bond(args).await,
        UnixCommand::Unbond(args) => link::cmd_unbond(args).await,
        UnixCommand::Agent(args) => agent::cmd_agent(args).await,
    }
}

pub(crate) async fn cmd_status(socket: PathBuf, json: bool) -> Result<(), CliError> {
    let report = client::status(&socket).await.map_err(|error| match error {
        // Protocol errors can quote an entire frame; daemon errors carry arbitrary text.
        client::ClientError::Protocol(_) | client::ClientError::Daemon(_) if json => {
            CliError::Serve("daemon status handshake failed".to_owned())
        }
        _ => CliError::Serve(format!("{error} (is `bleng-desktop serve` running?)")),
    })?;
    if json {
        // Hello identifies the platform, not the daemon's backend choice.
        let mut summary = diagnostic_json(
            None,
            report.platform,
            report.contract_version,
            &report.adapter,
        );
        summary["scanActive"] = report.scan_session.is_some().into();
        println!("{summary}");
        return Ok(());
    }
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

/// Open one lease, resolve the peer and connect.
async fn connect_for(args: &ClientArgs, peer: &PeerArgs) -> Result<(Session, String), CliError> {
    if peer.peripheral.is_none() && peer.name.is_none() {
        return Err(CliError::Usage(
            "give --peripheral <id> or --name <substring>".to_owned(),
        ));
    }
    if let Some(peripheral) = &peer.peripheral {
        bleng_wire::parse_id("peripheral", peripheral).map_err(CliError::Usage)?;
    }
    if let Some(name) = &peer.name
        && (name.is_empty() || name.len() > bleng_core::MAX_LOCAL_NAME_BYTES)
    {
        return Err(CliError::Usage(format!(
            "--name must be between 1 and {} bytes",
            bleng_core::MAX_LOCAL_NAME_BYTES
        )));
    }
    if peer.peripheral.is_none() && (peer.scan_timeout == 0 || peer.scan_timeout > 86_400) {
        return Err(CliError::Usage(
            "--scan-timeout must be between 1 and 86400 seconds".to_owned(),
        ));
    }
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
        let (mut $session, $connection) = $crate::unix_cli::connect_for(&$args, &$peer).await?;
        let outcome = async $body.await;
        $crate::unix_cli::release($session, &$connection).await;
        outcome
    }};
}
use with_peer;
