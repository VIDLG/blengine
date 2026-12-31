//! Link management, adapter/inventory, discovery, RSSI, MTU, PHY, priority, cache, and bond commands.

use std::time::Duration;

use bleng_wire::{ClientRequest, ServerFrame};

use crate::client::{self, Session};
use crate::{CliError, default_socket_path};

use super::args::{
    AdapterArgs, BondArgs, DevicesArgs, DiscoverArgs, MtuArgs, PhyArgs, PriorityArgs,
    RefreshCacheArgs, RssiArgs, UnbondArgs,
};
use super::{bond_timeout, operation_timeout, with_peer};

/// Lists what the running daemon's radio reports, with the same filters a browser or
/// editor plugin sends. The daemon owns the BLE engine.
pub(super) async fn cmd_discover(args: DiscoverArgs) -> Result<(), CliError> {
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
    if args.timeout == 0 || args.timeout > 86_400 {
        return Err(CliError::Usage(
            "--timeout must be between 1 and 86400 seconds".to_owned(),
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

pub(super) async fn cmd_devices(args: DevicesArgs) -> Result<(), CliError> {
    let services: Vec<String> = bleng_wire::canonical_uuids(&args.services)
        .map_err(CliError::Usage)?
        .into_iter()
        .map(|uuid| uuid.to_string())
        .collect();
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
        services,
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

pub(super) async fn cmd_adapter(args: AdapterArgs) -> Result<(), CliError> {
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

pub(super) async fn cmd_rssi(args: RssiArgs) -> Result<(), CliError> {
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

pub(super) async fn cmd_mtu(args: MtuArgs) -> Result<(), CliError> {
    if let Some(mtu) = args.request {
        bleng_core::validate_mtu(mtu).map_err(|failure| CliError::Usage(failure.message))?;
    }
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

pub(super) async fn cmd_phy(args: PhyArgs) -> Result<(), CliError> {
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

pub(super) async fn cmd_priority(args: PriorityArgs) -> Result<(), CliError> {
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

pub(super) async fn cmd_refresh_cache(args: RefreshCacheArgs) -> Result<(), CliError> {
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

pub(super) async fn cmd_bond(args: BondArgs) -> Result<(), CliError> {
    if let Some(pin) = args.pin.as_deref()
        && (pin.is_empty() || pin.len() > 16 || !pin.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(CliError::Usage(
            "--pin must be 1 to 16 ASCII digits".to_owned(),
        ));
    }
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

pub(super) async fn cmd_unbond(args: UnbondArgs) -> Result<(), CliError> {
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
