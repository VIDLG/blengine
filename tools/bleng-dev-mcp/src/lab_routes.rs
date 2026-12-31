//! MCP declarations for the catalog, operator-mounted evidence and offline jobs.

use bleng_mcp::{Empty, Reply, result};
use rmcp::{
    handler::server::{common::schema_for_output, wrapper::Parameters},
    model::CallToolResult,
    schemars, tool, tool_router,
};
use serde::Deserialize;

use super::{
    Server,
    lab::{self, Comparison, ProfileList, RunList, SceneList, Summary, Tier},
    process::{JobList, JobSnapshot, Suite},
};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scenes {
    #[serde(default)]
    tier: Tier,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    alias: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Compare {
    before: String,
    after: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    suite: Suite,
    /// Reuse this opaque ID only for retries of the same suite in this MCP process.
    #[schemars(length(min = 1, max = 64), regex(pattern = "^[A-Za-z0-9._:-]+$"))]
    request_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Job {
    job_id: String,
}

#[tool_router(router = catalog_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "List embedded RF scenes in execution order. Does not run any scene.",
        output_schema = schema_for_output::<Reply<SceneList>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn test_list_scenes(&self, Parameters(query): Parameters<Scenes>) -> CallToolResult {
        result(Ok(lab::scenes(query.tier)))
    }

    #[tool(
        description = "List frozen profile roles. No serial device is inspected.",
        output_schema = schema_for_output::<Reply<ProfileList>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn fixture_list_profiles(&self, _: Parameters<Empty>) -> CallToolResult {
        result(Ok(lab::profiles()))
    }
}

#[tool_router(router = evidence_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "List approved evidence aliases without exposing paths.",
        output_schema = schema_for_output::<Reply<RunList>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn evidence_list_runs(&self, _: Parameters<Empty>) -> CallToolResult {
        result(Ok(self.lab.runs()))
    }

    #[tool(
        description = "Verify an approved sealed run by alias. Does not grant host approval.",
        output_schema = schema_for_output::<Reply<Summary>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn evidence_verify(&self, Parameters(run): Parameters<Run>) -> CallToolResult {
        result(self.lab.verify(&run.alias).await)
    }

    #[tool(
        description = "Verify two approved runs and compare scene coverage, not performance.",
        output_schema = schema_for_output::<Reply<Comparison>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn evidence_compare(&self, Parameters(pair): Parameters<Compare>) -> CallToolResult {
        result(self.lab.compare(&pair.before, &pair.after).await)
    }
}

#[tool_router(router = jobs_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Start one offline suite. Retrying the same requestId and suite returns its job while retained. A job ID is not a pass.",
        output_schema = schema_for_output::<Reply<JobSnapshot>>(),
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn test_run(&self, Parameters(query): Parameters<Start>) -> CallToolResult {
        result(
            self.jobs
                .start(self.lab.root(), query.suite, query.request_id),
        )
    }

    #[tool(
        description = "List this MCP process's last 32 offline jobs, newest first, including any active job.",
        output_schema = schema_for_output::<Reply<JobList>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn test_list_jobs(&self, _: Parameters<Empty>) -> CallToolResult {
        result(self.jobs.list())
    }

    #[tool(
        description = "Read a retained offline job by jobId in this MCP process.",
        output_schema = schema_for_output::<Reply<JobSnapshot>>(),
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn test_job_status(&self, Parameters(query): Parameters<Job>) -> CallToolResult {
        result(self.jobs.status(&query.job_id))
    }

    #[tool(
        description = "Cancel only the matching offline job by jobId and wait for its outcome. Finished jobs are unchanged.",
        output_schema = schema_for_output::<Reply<JobSnapshot>>(),
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    async fn test_cancel_job(&self, Parameters(query): Parameters<Job>) -> CallToolResult {
        result(self.jobs.cancel(&query.job_id).await)
    }
}

#[test]
fn offline_inputs_require_camel_case_ids_and_fixed_suites() {
    use serde_json::{from_value, json};

    assert!(from_value::<Start>(json!({"suite":"engine", "requestId":"retry-1"})).is_ok());
    for invalid in [
        json!({"suite":"engine"}),
        json!({"suite":"engine", "request_id":"retry-1"}),
        json!({"suite":"engine", "requestId":"retry-1", "command":"other"}),
        json!({"suite":"other", "requestId":"retry-1"}),
    ] {
        assert!(from_value::<Start>(invalid).is_err());
    }
    assert!(from_value::<Job>(json!({"jobId":"example"})).is_ok());
    assert!(from_value::<Job>(json!({"job_id":"example"})).is_err());
}
