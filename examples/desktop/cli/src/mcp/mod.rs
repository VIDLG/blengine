//! MCP is a CLI transport, not a second BLE runtime or a daemon wire codec.

mod lab;
mod process;

use std::{path::PathBuf, sync::Arc, time::Duration};

use bleng::BackendChoice;
use bleng_core::ScanOptions;
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
    transport::{async_rw::AsyncRwTransport, stdio_pipes},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{CliError, assemble_bleng, diagnostic_json, scan_once};
use lab::{Lab, Tier};
use process::{Jobs, Suite};

type Answer = Result<Value, &'static str>;

#[derive(clap::Args)]
pub(crate) struct McpArgs {
    /// Read status from this existing daemon only. Scans still use the fake backend.
    #[cfg(unix)]
    #[arg(long, value_name = "SOCKET")]
    daemon_socket: Option<PathBuf>,
    /// Trusted BLEngine checkout for optional verifier/test commands (requires prepared Pixi).
    #[arg(long, value_name = "DIR")]
    lab_root: Option<PathBuf>,
    /// Expose this sealed run under a unique alias. Repeat for comparisons.
    #[arg(long, requires = "lab_root", value_name = "ALIAS=DIR")]
    evidence: Vec<String>,
    /// Permit one allowlisted offline test job at a time. Never runs real RF.
    #[arg(long, requires = "lab_root")]
    offline_tests: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Scenes {
    #[serde(default)]
    tier: Tier,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Run {
    alias: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Compare {
    before: String,
    after: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Start {
    suite: Suite,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Job {
    job_id: String,
}

fn result(answer: Answer) -> CallToolResult {
    match answer {
        Ok(value) => CallToolResult::structured(value),
        Err(reason) => CallToolResult::structured_error(json!({"error": reason})),
    }
}

struct Server {
    router: ToolRouter<Self>,
    lab: Lab,
    jobs: Arc<Jobs>,
    diagnostics: Arc<Semaphore>,
    #[cfg(unix)]
    daemon: Option<PathBuf>,
}

impl Server {
    fn new(args: McpArgs) -> Result<Self, CliError> {
        let mut router = Self::tool_router();
        if args.evidence.is_empty() {
            for name in ["lab_list_runs", "lab_verify_evidence", "lab_compare_runs"] {
                router.remove_route(name);
            }
        }
        if !args.offline_tests {
            for name in ["lab_run_offline", "lab_job_status", "lab_cancel_job"] {
                router.remove_route(name);
            }
        }
        Ok(Self {
            router,
            lab: Lab::new(args.lab_root, args.evidence)?,
            jobs: Arc::new(Jobs::default()),
            diagnostics: Arc::new(Semaphore::new(1)),
            #[cfg(unix)]
            daemon: args.daemon_socket,
        })
    }

    async fn diagnostic(&self, scan: bool) -> Answer {
        let permit = self
            .diagnostics
            .clone()
            .try_acquire_owned()
            .map_err(|_| "diagnostic busy")?;
        #[cfg(unix)]
        if !scan && let Some(path) = &self.daemon {
            let report = tokio::time::timeout(Duration::from_secs(10), crate::client::status(path))
                .await
                .map_err(|_| "daemon status timed out")?
                .map_err(|_| "daemon status unavailable")?;
            let mut value = diagnostic_json(
                None,
                report.platform,
                report.contract_version,
                &report.adapter,
            );
            value["source"] = json!("daemon");
            value["scanActive"] = json!(report.scan_session.is_some());
            return Ok(value);
        }
        // An MCP cancellation drops only its waiter. The owner still stops the
        // scan and confirms resource-zero before another diagnostic is admitted.
        tokio::spawn(async move {
            let _permit = permit;
            let (bleng, caps) = assemble_bleng(BackendChoice::InMemory).await.map_err(|_| "fake engine failed to open")?;
            let answer = if scan {
                let mut count = 0usize;
                let mut rows = Vec::new();
                scan_once(&bleng, 1, ScanOptions::default(), |_| {}, |ad| {
                    count += 1;
                    if rows.len() < 32 {
                        rows.push(json!({"rssi": ad.rssi, "services": ad.advertised_services.len()}));
                    }
                }).await.map(|()| json!({"source":"fake", "rfEvidence":false, "count":count, "results":rows}))
                    .map_err(|_| "fake scan failed")
            } else {
                let mut value = diagnostic_json(Some(BackendChoice::InMemory), caps.platform, caps.contract_version, &bleng.adapter_snapshot());
                value["source"] = json!("fake");
                value["resourcesZero"] = json!(true);
                Ok(value)
            };
            bleng.shutdown_checked().await.map_err(|_| "fake owner retirement unconfirmed")?;
            answer
        }).await.map_err(|_| "diagnostic worker stopped")?
    }
}

#[tool_router]
impl Server {
    #[tool(
        description = "Get the fake engine or configured daemon snapshot without peer identifiers."
    )]
    async fn bleng_status(&self, _: Parameters<Empty>) -> CallToolResult {
        result(self.diagnostic(false).await)
    }

    #[tool(description = "Run a one-second in-memory scan. Never a radio scan or RF evidence.")]
    async fn bleng_scan(&self, _: Parameters<Empty>) -> CallToolResult {
        result(self.diagnostic(true).await)
    }

    #[tool(
        description = "List the embedded RF scene catalog in execution order. Does not run any scene."
    )]
    fn lab_list_scenes(&self, Parameters(query): Parameters<Scenes>) -> CallToolResult {
        CallToolResult::structured(lab::scenes(query.tier))
    }

    #[tool(description = "List frozen profile roles. No serial device is inspected.")]
    fn lab_list_profiles(&self, _: Parameters<Empty>) -> CallToolResult {
        CallToolResult::structured(lab::profiles())
    }

    #[tool(description = "List approved evidence aliases without exposing paths.")]
    fn lab_list_runs(&self, _: Parameters<Empty>) -> CallToolResult {
        CallToolResult::structured(self.lab.runs())
    }

    #[tool(description = "Verify an approved sealed run by alias. Does not grant host approval.")]
    async fn lab_verify_evidence(&self, Parameters(run): Parameters<Run>) -> CallToolResult {
        result(self.lab.verify(&run.alias).await)
    }

    #[tool(description = "Verify two approved runs and compare scene coverage, not performance.")]
    async fn lab_compare_runs(&self, Parameters(pair): Parameters<Compare>) -> CallToolResult {
        result(self.lab.compare(&pair.before, &pair.after).await)
    }

    #[tool(description = "Start one fixed offline test suite. A job ID is not a pass.")]
    fn lab_run_offline(&self, Parameters(query): Parameters<Start>) -> CallToolResult {
        result(self.jobs.start(self.lab.root(), query.suite))
    }

    #[tool(description = "Read the current or last offline job of this MCP process.")]
    fn lab_job_status(&self, Parameters(query): Parameters<Job>) -> CallToolResult {
        result(self.jobs.status(&query.job_id))
    }

    #[tool(description = "Cancel only this process's matching offline job.")]
    async fn lab_cancel_job(&self, Parameters(query): Parameters<Job>) -> CallToolResult {
        result(self.jobs.cancel(&query.job_id).await)
    }
}

#[tool_handler(router = self.router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("bleng-desktop", env!("CARGO_PKG_VERSION")))
            .with_instructions("BLEngine diagnostics. Fake observations are never RF evidence. A verified bundle is not a host gate.")
    }
}

pub(crate) async fn run(args: McpArgs) -> Result<(), CliError> {
    let server = Server::new(args)?;
    let jobs = server.jobs.clone();
    let diagnostics = server.diagnostics.clone();
    let (input, output) = stdio_pipes();
    let transport = AsyncRwTransport::new(input, output).with_max_line_length(64 * 1024);
    let service = server
        .serve(transport)
        .await
        .map_err(|_| CliError::Serve("MCP initialization failed".into()))?;
    let reason = service.waiting().await;
    jobs.shutdown().await;
    let _drained = tokio::time::timeout(Duration::from_secs(15), diagnostics.acquire())
        .await
        .map_err(|_| CliError::Serve("MCP diagnostic cleanup timed out".into()))?;
    match reason {
        Ok(rmcp::service::QuitReason::Closed | rmcp::service::QuitReason::Cancelled) => Ok(()),
        _ => Err(CliError::Serve("MCP transport failed".into())),
    }
}
