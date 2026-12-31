//! Test the shipped binary over actual MCP stdio, outside the source tree.

use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

// Cargo may relink the binary with test-only features. The release job
// exercises a pinned copy of the production build instead.
fn executable() -> std::ffi::OsString {
    std::env::var_os("BLENG_TEST_CLI").unwrap_or_else(|| env!("CARGO_BIN_EXE_bleng-desktop").into())
}
const BOUND: Duration = Duration::from_secs(12);

struct Session {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    id: usize,
}

impl Session {
    async fn open(args: &[&str]) -> Self {
        let mut child = Command::new(executable())
            .arg("mcp")
            .args(args)
            .current_dir(std::env::temp_dir())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut client = Self {
            stdin: child.stdin.take().unwrap(),
            lines: BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
            id: 0,
        };
        let init = client
            .request(
                "initialize",
                json!({
                    "protocolVersion":"2025-11-25", "capabilities":{},
                    "clientInfo":{"name":"offline-test","version":"1"}
                }),
            )
            .await;
        assert_eq!(
            init["result"]["serverInfo"]["name"], "bleng-desktop",
            "{init}"
        );
        assert!(init["result"]["capabilities"]["tools"].is_object());
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        client
    }

    async fn send(&mut self, msg: Value) {
        self.stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params}))
            .await;
        let line = timeout(BOUND, self.lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .expect("server exited");
        let response: Value = serde_json::from_str(&line).expect("only JSON-RPC on stdout");
        assert_eq!(response["id"], self.id, "{response}");
        response
    }

    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
            .await
    }

    async fn ok(&mut self, name: &str, args: Value) -> Value {
        let reply = self.call(name, args).await;
        let result = &reply["result"];
        assert!(
            result["isError"] != true && result["structuredContent"].is_object(),
            "{name}: {reply}"
        );
        result["structuredContent"].clone()
    }

    async fn error(&mut self, name: &str, args: Value) -> Value {
        let reply = self.call(name, args).await;
        assert_eq!(reply["result"]["isError"], true, "{name}: {reply}");
        let error = &reply["result"]["structuredContent"]["error"];
        assert!(
            error["code"].is_string() && error["domain"].is_string(),
            "{reply}"
        );
        error.clone()
    }

    async fn scan(&mut self) -> Value {
        let scan = self.ok("bleng_scan", json!({"durationMs":150})).await;
        assert_eq!(scan["count"], 1, "{scan}");
        assert_eq!(scan["rfEvidence"], false);
        assert!(!scan.to_string().contains("FakePeripheral"));
        scan["results"][0].clone()
    }

    async fn tools(&mut self) -> Vec<String> {
        let response = self.request("tools/list", json!({})).await;
        response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| {
                assert_eq!(tool["outputSchema"]["type"], "object", "{tool}");
                for format in ["uint", "uint32", "uint64", "int16"] {
                    assert!(
                        !tool
                            .to_string()
                            .contains(&format!("\"format\":\"{format}\"")),
                        "{tool}"
                    );
                }
                assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
                for hint in [
                    "readOnlyHint",
                    "destructiveHint",
                    "idempotentHint",
                    "openWorldHint",
                ] {
                    assert!(tool["annotations"][hint].is_boolean(), "{tool}");
                }
                tool["name"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    async fn close(mut self) {
        drop(self.stdin);
        assert!(
            timeout(BOUND, self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(self.lines.next_line().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn scoped_ble_round_trip_and_revocation_over_stdio() {
    let mut client = Session::open(&["--allow-write"]).await;
    assert!(
        client
            .tools()
            .await
            .iter()
            .any(|name| name == "bleng_write")
    );
    let first = client.scan().await;
    let device = client.scan().await;
    assert_ne!(first["deviceRef"], device["deviceRef"]);
    let stale = client
        .ok(
            "bleng_connect",
            json!({"requestId":"old", "deviceRef":first["deviceRef"]}),
        )
        .await;
    assert_eq!(
        client
            .error("bleng_wait", json!({"operationRef":stale["operationRef"]}))
            .await["code"],
        "invalid_ref"
    );
    let args = json!({"requestId":"connect-1", "deviceRef":device["deviceRef"]});
    let ticket = client.ok("bleng_connect", args.clone()).await;
    assert_eq!(ticket, client.ok("bleng_connect", args).await);
    let link = client
        .ok("bleng_wait", json!({"operationRef":ticket["operationRef"]}))
        .await;
    assert_eq!(link["state"], "connected");
    let connection = json!({"connectionRef":link["connectionRef"]});
    let db = client.ok("bleng_discover", connection.clone()).await;
    let old = json!({"characteristicRef":db["characteristics"][0]["characteristicRef"]});
    let db = client.ok("bleng_discover", connection.clone()).await;
    let key = &db["characteristics"][0]["characteristicRef"];
    let attribute = json!({"characteristicRef":key});
    assert_eq!(client.error("bleng_read", old).await["code"], "invalid_ref");
    assert_eq!(
        client.ok("bleng_read", attribute.clone()).await["valueBase64"],
        "aGVsbG8="
    );
    let mut write = json!({"characteristicRef":key,"requestId":"write-1","valueBase64":"%"});
    assert_eq!(
        client.error("bleng_write", write.clone()).await["code"],
        "invalid_value"
    );
    write["valueBase64"] = json!("AQI=");
    let ticket = client.ok("bleng_write", write.clone()).await;
    assert_eq!(ticket, client.ok("bleng_write", write.clone()).await);
    write["valueBase64"] = json!("AwQ=");
    assert_eq!(
        client.error("bleng_write", write).await["code"],
        "request_id_conflict"
    );
    let operation = json!({"operationRef":ticket["operationRef"]});
    assert_eq!(
        client.ok("bleng_wait", operation.clone()).await["state"],
        "written"
    );
    assert_eq!(
        client.ok("bleng_read", attribute.clone()).await["valueBase64"],
        "AQI="
    );
    let sub = client.ok("bleng_subscribe", attribute.clone()).await;
    let subscription = json!({"subscriptionRef":sub["subscriptionRef"]});
    let snapshot = client.ok("bleng_status", json!({})).await;
    assert_eq!(snapshot["connectionRefs"], json!([link["connectionRef"]]));
    assert_eq!(
        snapshot["subscriptionRefs"],
        json!([sub["subscriptionRef"]])
    );
    assert_eq!(
        client.ok("bleng_receive", subscription.clone()).await["valueBase64"],
        "bm90aWZ5"
    );
    assert_eq!(
        client
            .ok(
                "bleng_receive",
                json!({"subscriptionRef":sub["subscriptionRef"], "timeoutMs":10})
            )
            .await["state"],
        "quiet"
    );
    client.ok("bleng_unsubscribe", subscription.clone()).await;
    assert_eq!(
        client.error("bleng_receive", subscription).await["code"],
        "invalid_ref"
    );
    client.ok("bleng_disconnect", connection).await;
    assert_eq!(
        client.error("bleng_read", attribute).await["code"],
        "invalid_ref"
    );
    assert_eq!(
        client.ok("bleng_close", json!({})).await["localOwnerShutdown"],
        true
    );
    assert_eq!(
        client.error("bleng_wait", operation).await["code"],
        "invalid_ref"
    );
    assert_eq!(
        client.ok("bleng_status", json!({})).await["connectionRefs"],
        json!([])
    );
    client.close().await;
}

#[tokio::test]
async fn pending_wait_is_not_cancel_and_cancel_is_not_a_terminal() {
    // In-memory backend's intentionally blocked peer, not a physical fixture.
    let mut client =
        Session::open(&["--allow-service", "fd980000-0000-4000-8000-000000000000"]).await;
    let device = client.scan().await;
    let ticket = client
        .ok(
            "bleng_connect",
            json!({"deviceRef":device["deviceRef"], "requestId":"blocked"}),
        )
        .await;
    let key = json!({"operationRef":ticket["operationRef"]});
    assert_eq!(
        client
            .ok(
                "bleng_wait",
                json!({"operationRef":ticket["operationRef"], "timeoutMs":10})
            )
            .await["state"],
        "pending"
    );
    assert_eq!(
        client.error("bleng_status", json!({})).await["code"],
        "busy"
    );
    assert_eq!(
        client
            .error("bleng_cancel", json!({"operationRef":"foreign"}))
            .await["code"],
        "invalid_ref"
    );
    assert_eq!(
        client.ok("bleng_cancel", key.clone()).await["outcome"],
        "requested"
    );
    let error = client.error("bleng_wait", key).await;
    assert_eq!(error["code"], "bleng.cancelled", "{error}");
    assert_eq!(
        client.ok("bleng_status", json!({})).await["connectionRefs"],
        json!([])
    );
    client.close().await;
}

fn refused(reply: Value) {
    assert!(
        reply["error"].is_object() || reply["result"]["isError"] == true,
        "{reply}"
    );
}

#[tokio::test]
async fn standalone_tools_have_no_python_checkout_or_device_dependency() {
    let mut client = Session::open(&[]).await;
    let names = client.tools().await;
    assert_eq!(names.len(), 13);
    assert!(
        names
            .iter()
            .all(|name| name.starts_with("bleng_") && name != "bleng_write")
    );
    refused(client.call("lab_list_scenes", json!({})).await);
    refused(client.call("bleng_write", json!({})).await);
    let info = client.ok("bleng_info", json!({})).await;
    assert_eq!(info["source"], "fake");
    assert_eq!(info["writeEnabled"], false);
    assert_eq!(
        client.ok("bleng_status", json!({})).await["connectionRefs"],
        json!([])
    );
    let error = client
        .error("bleng_scan", json!({"backend":"private-marker"}))
        .await;
    assert_eq!(error["code"], "invalid_arguments");
    assert!(!error.to_string().contains("private-marker"));
    client.close().await;
}

#[cfg(not(feature = "lab"))]
#[test]
fn shipped_cli_does_not_accept_laboratory_flags() {
    for flag in [
        "--lab-catalog",
        "--lab-root",
        "--offline-tests",
        "--evidence",
    ] {
        let output = std::process::Command::new(executable())
            .args(["mcp", flag])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected argument"));
    }
}

#[cfg(feature = "lab")]
#[tokio::test]
async fn offline_catalog_requires_an_explicit_opt_in() {
    let mut client = Session::open(&["--lab-catalog"]).await;
    for (tier, count) in [("quick", 3), ("smoke", 5), ("gate", 17), ("full", 18)] {
        let reply = client.call("lab_list_scenes", json!({"tier":tier})).await;
        let content = &reply["result"]["structuredContent"];
        assert_eq!(content["scenes"].as_array().unwrap().len(), count);
        assert_eq!(content["acceptanceTier"], tier == "full");
    }
    let profiles = client.call("lab_list_profiles", json!({})).await;
    assert_eq!(
        profiles["result"]["structuredContent"]["profiles"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        profiles["result"]["structuredContent"]["deviceInspected"],
        false
    );
    assert_eq!(client.tools().await.len(), 15);
    refused(
        client
            .call("lab_list_scenes", json!({"tier":"whatever"}))
            .await,
    );
    refused(client.call("bleng_scan", json!({"backend":"apple"})).await);
    refused(
        client
            .call("lab_verify_evidence", json!({"alias":"test"}))
            .await,
    );
    refused(
        client
            .call("lab_run_offline", json!({"suite":"engine"}))
            .await,
    );
    client.close().await;
}

#[cfg(feature = "lab")]
#[tokio::test]
async fn lab_mounts_are_explicit_and_callers_cannot_supply_paths_or_commands() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf();
    let dir = root.to_str().unwrap();
    let mount = format!("candidate={dir}");
    let mut client =
        Session::open(&["--lab-root", dir, "--evidence", &mount, "--offline-tests"]).await;
    assert_eq!(client.tools().await.len(), 22);
    assert_eq!(
        client.ok("lab_list_jobs", json!({})).await["jobs"],
        json!([])
    );
    assert_eq!(
        client
            .error("lab_cancel_job", json!({"jobId":"foreign"}))
            .await["code"],
        "unknown_job"
    );
    let list = client.call("lab_list_runs", json!({})).await;
    assert_eq!(
        list["result"]["structuredContent"]["aliases"],
        json!(["candidate"])
    );
    assert!(!list.to_string().contains(dir));
    refused(
        client
            .call("lab_verify_evidence", json!({"alias":dir}))
            .await,
    );
    refused(
        client
            .call("lab_run_offline", json!({"suite":"rf::rust-apple"}))
            .await,
    );
    refused(
        client
            .call("lab_cancel_job", json!({"job_id":"foreign"}))
            .await,
    );
    client.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn shared_daemon_is_scoped_and_survives_mcp_exit() {
    let path = format!("/tmp/bleng-mcp-{}.sock", std::process::id());
    let mut daemon = Command::new(executable())
        .args(["serve", "--backend", "fake", "--socket", &path])
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    timeout(BOUND, async {
        while !std::path::Path::new(&path).exists() {
            assert!(daemon.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let mut local = Session::open(&[]).await;
    let device = local.scan().await;
    let service = device["serviceUuids"][0].as_str().unwrap();
    let mut shared = Session::open(&["--daemon-socket", &path, "--allow-service", service]).await;
    assert_eq!(
        shared.ok("bleng_status", json!({})).await["source"],
        "daemon"
    );
    let own = shared.scan().await;
    let ticket = shared
        .ok(
            "bleng_connect",
            json!({"requestId":"foreign", "deviceRef":device["deviceRef"]}),
        )
        .await;
    assert_eq!(
        shared
            .error("bleng_wait", json!({"operationRef":ticket["operationRef"]}))
            .await["code"],
        "invalid_ref"
    );
    let ticket = shared
        .ok(
            "bleng_connect",
            json!({"requestId":"own", "deviceRef":own["deviceRef"]}),
        )
        .await;
    assert_eq!(
        shared
            .ok("bleng_wait", json!({"operationRef":ticket["operationRef"]}))
            .await["state"],
        "connected"
    );
    let pid = rustix::process::Pid::from_raw(shared.child.id().unwrap() as i32).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    // Keep stdin open: the parent may send SIGTERM without first closing its pipe.
    assert!(
        timeout(BOUND, shared.child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let mut observer = Session::open(&["--daemon-socket", &path]).await;
    assert_eq!(
        observer.ok("bleng_status", json!({})).await["source"],
        "daemon"
    );
    observer.close().await;
    local.close().await;
    let pid = rustix::process::Pid::from_raw(daemon.id().unwrap() as i32).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    assert!(
        timeout(BOUND, daemon.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert!(!std::path::Path::new(&path).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn missing_daemon_never_falls_back_or_leaks_path() {
    let mut client = Session::open(&["--daemon-socket", "private-missing.sock"]).await;
    assert_eq!(
        client.tools().await,
        ["bleng_close", "bleng_info", "bleng_status"]
    );
    refused(client.call("bleng_scan", json!({})).await);
    let reply = client.error("bleng_status", json!({})).await;
    assert!(!reply.to_string().contains("private-missing"));
    assert_eq!(reply["code"], "daemon_unavailable");
    client.close().await;
    let mut scoped = Session::open(&[
        "--daemon-socket",
        "private-missing.sock",
        "--allow-service",
        "fff0",
    ])
    .await;
    assert_eq!(
        scoped.error("bleng_scan", json!({})).await["code"],
        "daemon_unavailable"
    );
    scoped.close().await;
}
