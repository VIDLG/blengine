//! Test the shipped binary over actual MCP stdio, outside the source tree.

use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

const CLI: &str = env!("CARGO_BIN_EXE_bleng-desktop");
const BOUND: Duration = Duration::from_secs(12);

struct Session {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    id: usize,
}

impl Session {
    async fn open(args: &[&str]) -> Self {
        let mut child = Command::new(CLI)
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

fn refused(reply: Value) {
    assert!(
        reply["error"].is_object() || reply["result"]["isError"] == true,
        "{reply}"
    );
}

#[tokio::test]
async fn standalone_tools_have_no_python_checkout_or_device_dependency() {
    let mut client = Session::open(&[]).await;
    let response = client.request("tools/list", json!({})).await;
    let mut names: Vec<_> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "bleng_scan",
            "bleng_status",
            "lab_list_profiles",
            "lab_list_scenes"
        ]
    );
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
    let status = client.call("bleng_status", json!({})).await;
    assert_eq!(
        status["result"]["structuredContent"]["resourcesZero"], true,
        "{status}"
    );
    let scan = client.call("bleng_scan", json!({})).await;
    let summary = &scan["result"]["structuredContent"];
    assert_eq!(summary["source"], "fake", "{scan}");
    assert_eq!(summary["rfEvidence"], false);
    assert!(summary["count"].as_u64().unwrap() > 0);
    assert!(!scan.to_string().contains("FakePeripheral"));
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

#[tokio::test]
async fn lab_mounts_are_explicit_and_callers_cannot_supply_paths_or_commands() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf();
    let dir = root.to_str().unwrap();
    let mount = format!("candidate={dir}");
    let mut client =
        Session::open(&["--lab-root", dir, "--evidence", &mount, "--offline-tests"]).await;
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
async fn missing_daemon_never_falls_back_or_leaks_path() {
    let mut client = Session::open(&["--daemon-socket", "private-missing.sock"]).await;
    let reply = client.call("bleng_status", json!({})).await;
    assert!(!reply.to_string().contains("private-missing"));
    refused(reply);
    client.close().await;
}
