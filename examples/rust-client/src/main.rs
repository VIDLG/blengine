//! Ask an existing daemon for its adapter state. Never open another radio owner.

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("expected a Unix socket path")?;
    let report = bleng_client::status(std::path::Path::new(&socket)).await?;
    println!(
        "platform={} adapter={} contract={}",
        report.platform, report.adapter.state, report.contract_version
    );
    Ok(())
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("bleng: this client example requires Unix sockets");
    std::process::ExitCode::FAILURE
}
