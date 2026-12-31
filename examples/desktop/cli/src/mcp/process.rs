//! Only operator-enabled workspace tools may launch a process. MCP stdout is never inherited.

use std::{path::Path, process::Stdio, sync::Mutex, time::Duration};

use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::watch,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::Answer;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Suite {
    Engine,
    Conformance,
    FixtureContracts,
}

impl Suite {
    fn recipe(self) -> &'static str {
        match self {
            Self::Engine => "test::bleng",
            Self::Conformance => "test::conformance",
            Self::FixtureContracts => "rf::rust",
        }
    }
}

fn pixi(root: &Path) -> Command {
    let mut command = Command::new("pixi");
    command
        .current_dir(root)
        .args(["run", "--locked", "--no-install"])
        .env("CARGO_NET_OFFLINE", "true")
        .env("BLENG_VERBOSE", "false")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    command
}

// Keep the group leader unreaped while signalling. A reused PID must never
// become the target of a delayed timeout or a second cancellation.
struct OwnedChild(Child);

impl OwnedChild {
    fn stop(&mut self) -> bool {
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let Some(id) = self.0.id() else { return true };
            let Some(group) = i32::try_from(id)
                .ok()
                .filter(|id| *id > 1)
                .and_then(Pid::from_raw)
            else {
                return false;
            };
            matches!(
                kill_process_group(group, Signal::KILL),
                Ok(()) | Err(rustix::io::Errno::SRCH)
            )
        }
        #[cfg(not(unix))]
        {
            self.0.start_kill().is_ok()
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.0.id().is_some() {
            self.stop();
        }
    }
}

pub(super) async fn verify(root: &Path, path: &Path) -> Result<Vec<u8>, &'static str> {
    let child = pixi(root)
        .args(["python", "-B", "-m", "tools.rf.evidence", "--summary-json"])
        .arg(path)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "verifier unavailable")?;
    let mut child = OwnedChild(child);
    timeout(Duration::from_secs(20), async {
        let mut output = Vec::new();
        let mut stream = child
            .0
            .stdout
            .take()
            .ok_or("verifier unavailable")?
            .take(65537);
        stream
            .read_to_end(&mut output)
            .await
            .map_err(|_| "verifier output failed")?;
        if output.len() > 65536 || !child.0.wait().await.is_ok_and(|s| s.success()) {
            return Err("evidence verification failed");
        }
        Ok(output)
    })
    .await
    .map_err(|_| "verifier timed out")?
}

#[derive(Clone)]
struct Job {
    id: String,
    stop: CancellationToken,
    status: watch::Receiver<&'static str>,
}

impl Job {
    fn snapshot(&self) -> Value {
        json!({"jobId": self.id, "state": *self.status.borrow(), "rfEvidence": false})
    }

    async fn cancel(mut self) -> Answer {
        self.stop.cancel();
        self.status
            .wait_for(|state| *state != "running")
            .await
            .map_err(|_| "cleanup unconfirmed")?;
        Ok(self.snapshot())
    }
}

#[derive(Default)]
pub(super) struct Jobs(Mutex<Option<Job>>);

impl Jobs {
    pub(super) fn start(&self, root: Option<&Path>, suite: Suite) -> Answer {
        let root = root.ok_or("lab disabled")?;
        let mut slot = self.0.lock().map_err(|_| "jobs unavailable")?;
        if slot
            .as_ref()
            .is_some_and(|job| matches!(*job.status.borrow(), "running" | "cleanup_unconfirmed"))
        {
            return Err("offline job active or cleanup unconfirmed");
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| "job identity unavailable")?;
        let id = format!("{:032x}", u128::from_be_bytes(bytes));
        let child = pixi(root)
            .args(["just", suite.recipe()])
            .spawn()
            .map_err(|_| "offline runner unavailable")?;
        let mut child = OwnedChild(child);
        let stop = CancellationToken::new();
        let (tx, status) = watch::channel("running");
        let job = Job {
            id,
            stop: stop.clone(),
            status,
        };
        let reply = job.snapshot();
        *slot = Some(job);
        tokio::spawn(async move {
            let reason = tokio::select! {
                biased;
                result = child.0.wait() => {
                    tx.send_replace(match result {
                        Ok(s) if s.success() => "passed",
                        Ok(_) => "failed",
                        Err(_) => "cleanup_unconfirmed",
                    });
                    return;
                }
                () = stop.cancelled() => "cancelled",
                () = tokio::time::sleep(Duration::from_secs(180)) => "timed_out",
            };
            let stopped = child.stop()
                && matches!(
                    timeout(Duration::from_secs(3), child.0.wait()).await,
                    Ok(Ok(_))
                );
            tx.send_replace(if stopped {
                reason
            } else {
                "cleanup_unconfirmed"
            });
        });
        Ok(reply)
    }

    fn get(&self, id: &str) -> Result<Job, &'static str> {
        self.0
            .lock()
            .map_err(|_| "jobs unavailable")?
            .as_ref()
            .filter(|job| job.id == id)
            .cloned()
            .ok_or("unknown offline job")
    }

    pub(super) fn status(&self, id: &str) -> Answer {
        Ok(self.get(id)?.snapshot())
    }

    pub(super) async fn cancel(&self, id: &str) -> Answer {
        self.get(id)?.cancel().await
    }

    pub(super) async fn shutdown(&self) {
        let current = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(job) = current {
            let _ = job.cancel().await;
        }
    }
}
