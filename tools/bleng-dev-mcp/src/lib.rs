//! Developer-only tools for the BLEngine MCP stdio server.

#![forbid(unsafe_code)]

mod lab;
mod lab_routes;
mod process;

use std::{future::Future, path::PathBuf, sync::Arc};

use bleng_mcp::{Config, McpError};
use lab::Lab;
use process::Jobs;

struct Server {
    lab: Lab,
    jobs: Arc<Jobs>,
}

/// Serve the public BLE tools plus only the developer tools authorized at startup.
pub async fn serve_stdio(
    config: Config,
    shutdown: impl Future<Output = ()>,
    catalog: bool,
    root: Option<PathBuf>,
    evidence: Vec<String>,
    offline_tests: bool,
) -> Result<(), McpError> {
    if root.is_none() {
        if !evidence.is_empty() || offline_tests {
            return Err(McpError::Usage(
                "lab operations require a trusted checkout".into(),
            ));
        }
        if !catalog {
            return bleng_mcp::serve_stdio(config, shutdown).await;
        }
    }

    let mut router = Server::catalog_router();
    if !evidence.is_empty() {
        router += Server::evidence_router();
    }
    if offline_tests {
        router += Server::jobs_router();
    }
    let lab = Lab::new(root, evidence)?;
    let jobs = Arc::new(Jobs::default());
    let handler = Server {
        lab,
        jobs: Arc::clone(&jobs),
    };
    let outcome = async {
        let config = config.with_tools(Arc::new(handler), router)?;
        bleng_mcp::serve_stdio(config, shutdown).await
    }
    .await;
    jobs.shutdown().await;
    outcome
}
