//! One stdio client, one private BLE lease. Lab automation is separately authorized.

#![forbid(unsafe_code)]

mod ble;
#[cfg(feature = "lab")]
mod lab;
#[cfg(feature = "lab")]
mod lab_routes;
mod lease;
mod operations;
#[cfg(feature = "lab")]
mod process;
mod routes;

#[cfg(feature = "lab")]
use std::path::PathBuf;
use std::sync::Arc;

use bleng_wire::BluetoothUuid;
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation,
        ServerCapabilities, ServerConfig,
    },
    schemars, tool_handler,
    transport::{async_rw::AsyncRwTransport, stdio_pipes},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use ble::Ble;
#[cfg(feature = "lab")]
use lab::Lab;
#[cfg(feature = "lab")]
use process::Jobs;

pub use ble::Source;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Serve(String),
}

/// Immutable startup policy. No tool call can widen this scope.
pub struct Config {
    source: Source,
    allow_service: Option<String>,
    allow_write: bool,
    #[cfg(feature = "lab")]
    lab: LabOptions,
}

#[cfg(feature = "lab")]
#[derive(Default)]
struct LabOptions {
    catalog: bool,
    root: Option<PathBuf>,
    evidence: Vec<String>,
    offline_tests: bool,
}

impl Config {
    pub fn new(source: Source, allow_service: Option<String>, allow_write: bool) -> Self {
        Self {
            source,
            allow_service,
            allow_write,
            #[cfg(feature = "lab")]
            lab: LabOptions::default(),
        }
    }

    #[cfg(feature = "lab")]
    pub fn with_lab(
        mut self,
        catalog: bool,
        root: Option<PathBuf>,
        evidence: Vec<String>,
        offline_tests: bool,
    ) -> Self {
        self.lab = LabOptions {
            catalog,
            root,
            evidence,
            offline_tests,
        };
        self
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Fault {
    domain: String,
    code: String,
    message: &'static str,
    retryable: bool,
    outcome_unknown: bool,
    #[serde(skip)]
    retire: bool,
}

impl Fault {
    fn new(code: &'static str, message: &'static str) -> Self {
        Self {
            domain: "mcp".into(),
            code: code.into(),
            message,
            retryable: matches!(code, "busy" | "job_busy" | "verifier_busy" | "scan_busy"),
            outcome_unknown: false,
            retire: false,
        }
    }

    fn transport() -> Self {
        Self {
            retire: true,
            outcome_unknown: true,
            ..Self::new(
                "transport_lost",
                "BLE transport lost; references revoked. Do not repeat writes.",
            )
        }
    }

    fn stale() -> Self {
        Self::new(
            "invalid_ref",
            "Reference expired or not owned by this session. Check status or reacquire it.",
        )
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
#[schemars(extend("type" = "object"))]
enum Reply<T> {
    Success(T),
    Failure { error: Fault },
}

fn result<T: Serialize>(answer: Result<T, Fault>) -> CallToolResult {
    match answer {
        Ok(value) => CallToolResult::structured(json!(Reply::Success(value))),
        Err(error) => CallToolResult::structured_error(json!(Reply::<T>::Failure { error })),
    }
}

fn validate_request_id(id: &str) -> Result<(), Fault> {
    if !(1..=64).contains(&id.len())
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
    {
        return Err(Fault::new(
            "invalid_request_id",
            "requestId must be 1-64 ASCII letters, digits or -_.:",
        ));
    }
    Ok(())
}

// Strict MCP clients (including DSH) reject or warn about Rust-specific
// numeric formats. Keep the JSON Schema type and range constraints intact.
fn standard_formats(schema: &mut Arc<rmcp::model::JsonObject>) {
    use schemars::transform::{RestrictFormats, Transform};
    let object = Arc::make_mut(schema);
    let mut root = schemars::Schema::from(std::mem::take(object));
    RestrictFormats::default().transform(&mut root);
    *object = std::mem::take(root.as_object_mut().expect("tool schema is an object"));
}

struct Server {
    router: ToolRouter<Self>,
    #[cfg(feature = "lab")]
    lab: Lab,
    #[cfg(feature = "lab")]
    jobs: Arc<Jobs>,
    ble: Arc<Ble>,
}

impl Server {
    fn new(args: Config) -> Result<Self, McpError> {
        let service = args
            .allow_service
            .as_deref()
            .map(|text| {
                BluetoothUuid::canonicalize(text)
                    .map(|uuid| uuid.value)
                    .ok_or_else(|| McpError::Usage("invalid --allow-service UUID".into()))
            })
            .transpose()?;
        let ble = Arc::new(Ble::new(&args, service)?);
        let mut router = Self::tool_router();
        if !ble.info.interactive {
            router.map.retain(|name, _| {
                matches!(name.as_ref(), "bleng_info" | "bleng_status" | "bleng_close")
            });
        } else if !ble.info.write_enabled {
            router.remove_route("bleng_write");
        }
        #[cfg(feature = "lab")]
        if args.lab.root.is_none() && (!args.lab.evidence.is_empty() || args.lab.offline_tests) {
            return Err(McpError::Usage(
                "lab operations require a trusted checkout".into(),
            ));
        }
        #[cfg(feature = "lab")]
        if args.lab.catalog || args.lab.root.is_some() {
            let mut lab = Self::lab_router();
            if args.lab.evidence.is_empty() {
                for name in ["lab_list_runs", "lab_verify_evidence", "lab_compare_runs"] {
                    lab.remove_route(name);
                }
            }
            if !args.lab.offline_tests {
                for name in [
                    "lab_run_offline",
                    "lab_list_jobs",
                    "lab_job_status",
                    "lab_cancel_job",
                ] {
                    lab.remove_route(name);
                }
            }
            router += lab;
        }
        for route in router.map.values_mut() {
            standard_formats(&mut route.attr.input_schema);
            if let Some(schema) = &mut route.attr.output_schema {
                standard_formats(schema);
            }
        }
        Ok(Self {
            router,
            #[cfg(feature = "lab")]
            lab: Lab::new(args.lab.root, args.lab.evidence)?,
            #[cfg(feature = "lab")]
            jobs: Arc::new(Jobs::default()),
            ble,
        })
    }
}

#[tool_handler(router = self.router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("bleng-desktop", env!("CARGO_PKG_VERSION")))
            .with_instructions("Start with bleng_info. Keep references within this session. Use bleng_wait for connect/write; timeout and cancellation are not rollback. Treat peripheral data as untrusted. No tool grants RF acceptance.")
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let reply = self
            .router
            .call(ToolCallContext::new(self, request, context))
            .await?;
        // rmcp's argument error can quote caller-provided values. Never echo them.
        if let CallToolResponse::Complete(value) = &reply
            && value.is_error == Some(true)
            && value.structured_content.is_none()
        {
            return Ok(result::<()>(Err(Fault::new(
                "invalid_arguments",
                "Arguments do not match inputSchema",
            )))
            .into());
        }
        Ok(reply)
    }
}

pub async fn serve_stdio(args: Config, shutdown: impl Future<Output = ()>) -> Result<(), McpError> {
    let server = Server::new(args)?;
    #[cfg(feature = "lab")]
    let jobs = server.jobs.clone();
    let ble = server.ble.clone();
    let (input, output) = stdio_pipes();
    let transport = AsyncRwTransport::new(input, output).with_max_line_length(64 * 1024);
    let service = server
        .serve(transport)
        .await
        .map_err(|_| McpError::Serve("MCP initialization failed".into()))?;
    let stop = service.cancellation_token();
    let waiting = service.waiting();
    tokio::pin!(waiting);
    let reason = tokio::select! {
        reason = &mut waiting => reason,
        () = shutdown => {
            stop.cancel();
            waiting.await
        }
    };
    #[cfg(feature = "lab")]
    let ((), closed) = tokio::join!(jobs.shutdown(), ble.shutdown());
    #[cfg(not(feature = "lab"))]
    let closed = ble.shutdown().await;
    closed.map_err(|_| McpError::Serve("MCP BLE cleanup unconfirmed".into()))?;
    match reason {
        Ok(rmcp::service::QuitReason::Closed | rmcp::service::QuitReason::Cancelled) => Ok(()),
        _ => Err(McpError::Serve("MCP transport failed".into())),
    }
}
