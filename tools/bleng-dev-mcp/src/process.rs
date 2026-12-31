//! Only operator-enabled workspace tools may launch a process. MCP stdout is never inherited.

use std::{collections::VecDeque, path::Path, process::Stdio, sync::Mutex, time::Duration};

use bleng_mcp::{Fault, validate_request_id};
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::watch,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const HISTORY_LIMIT: usize = 32;

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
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

pub(super) async fn verify(root: &Path, path: &Path) -> Result<Vec<u8>, Fault> {
    let unavailable = || Fault::new("verifier_unavailable", "verifier unavailable");
    let child = pixi(root)
        .args(["python", "-B", "-m", "tools.rf.evidence", "--summary-json"])
        .arg(path)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| unavailable())?;
    let mut child = OwnedChild(child);
    timeout(Duration::from_secs(20), async {
        let mut output = Vec::new();
        let mut stream = child.0.stdout.take().ok_or_else(unavailable)?.take(65537);
        stream
            .read_to_end(&mut output)
            .await
            .map_err(|_| Fault::new("verifier_output", "verifier output failed"))?;
        if output.len() > 65536 || !child.0.wait().await.is_ok_and(|s| s.success()) {
            return Err(Fault::new(
                "verification_failed",
                "evidence verification failed",
            ));
        }
        Ok(output)
    })
    .await
    .map_err(|_| Fault::new("verifier_timeout", "verifier timed out"))?
}

#[derive(Clone, Copy, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
enum State {
    Running,
    Passed,
    Failed,
    Cancelled,
    TimedOut,
    CleanupUnconfirmed,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct JobSnapshot {
    job_id: String,
    request_id: String,
    suite: Suite,
    state: State,
    rf_evidence: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct JobList {
    jobs: Vec<JobSnapshot>,
}

#[derive(Clone)]
struct Job {
    id: String,
    request_id: String,
    suite: Suite,
    stop: CancellationToken,
    status: watch::Receiver<State>,
}

impl Job {
    fn state(&self) -> State {
        // A lost owner is not proof that its process group retired.
        let closed = self.status.has_changed().is_err();
        match *self.status.borrow() {
            State::Running if closed => State::CleanupUnconfirmed,
            state => state,
        }
    }

    fn snapshot(&self) -> JobSnapshot {
        JobSnapshot {
            job_id: self.id.clone(),
            request_id: self.request_id.clone(),
            suite: self.suite,
            state: self.state(),
            rf_evidence: false,
        }
    }

    async fn cancel(mut self) -> JobSnapshot {
        if self.state() == State::Running {
            self.stop.cancel();
            let _ = self.status.wait_for(|state| *state != State::Running).await;
        }
        self.snapshot()
    }
}

async fn supervise(mut child: OwnedChild, stop: CancellationToken, tx: watch::Sender<State>) {
    let reason = tokio::select! {
        biased;
        result = child.0.wait() => {
            tx.send_replace(match result {
                Ok(s) if s.success() => State::Passed,
                Ok(_) => State::Failed,
                Err(_) => State::CleanupUnconfirmed,
            });
            return;
        }
        () = stop.cancelled() => State::Cancelled,
        () = tokio::time::sleep(Duration::from_secs(180)) => State::TimedOut,
    };
    let stopped = child.stop()
        && matches!(
            timeout(Duration::from_secs(3), child.0.wait()).await,
            Ok(Ok(_))
        );
    tx.send_replace(if stopped {
        reason
    } else {
        State::CleanupUnconfirmed
    });
}

#[derive(Default)]
struct History {
    jobs: VecDeque<Job>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Jobs(Mutex<History>);

impl Jobs {
    fn history(&self) -> Result<std::sync::MutexGuard<'_, History>, Fault> {
        self.0
            .lock()
            .map_err(|_| Fault::new("jobs_unavailable", "jobs unavailable"))
    }

    pub(super) fn start(
        &self,
        root: Option<&Path>,
        suite: Suite,
        request_id: String,
    ) -> Result<JobSnapshot, Fault> {
        let root = root.ok_or_else(|| Fault::new("lab_disabled", "lab disabled"))?;
        self.submit(suite, request_id, |stop, tx| {
            let child = pixi(root)
                .args(["just", suite.recipe()])
                .spawn()
                .map_err(|_| Fault::new("runner_unavailable", "offline runner unavailable"))?;
            tokio::spawn(supervise(OwnedChild(child), stop, tx));
            Ok(())
        })
    }

    fn submit(
        &self,
        suite: Suite,
        request_id: String,
        launch: impl FnOnce(CancellationToken, watch::Sender<State>) -> Result<(), Fault>,
    ) -> Result<JobSnapshot, Fault> {
        validate_request_id(&request_id)?;
        // Check retries, launch and publish under one lock. Failed launches do not
        // consume a request ID or evict a retained result.
        let mut history = self.history()?;
        if history.closed {
            return Err(Fault::new("jobs_unavailable", "jobs unavailable"));
        }
        if let Some(job) = history.jobs.iter().find(|job| job.request_id == request_id) {
            if job.suite != suite {
                return Err(Fault::new(
                    "request_id_conflict",
                    "requestId already used for another suite",
                ));
            }
            return Ok(job.snapshot());
        }
        match history.jobs.front().map(Job::state) {
            Some(State::Running) => return Err(Fault::new("job_busy", "offline job active")),
            Some(State::CleanupUnconfirmed) => {
                return Err(Fault::new(
                    "cleanup_unconfirmed",
                    "offline job cleanup unconfirmed",
                ));
            }
            _ => {}
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes)
            .map_err(|_| Fault::new("job_id_unavailable", "job identity unavailable"))?;
        let (tx, status) = watch::channel(State::Running);
        let job = Job {
            id: format!("{:032x}", u128::from_be_bytes(bytes)),
            request_id,
            suite,
            stop: CancellationToken::new(),
            status,
        };
        launch(job.stop.clone(), tx)?;
        let reply = job.snapshot();
        if history.jobs.len() == HISTORY_LIMIT {
            history.jobs.pop_back();
        }
        history.jobs.push_front(job);
        Ok(reply)
    }

    fn get(&self, id: &str) -> Result<Job, Fault> {
        self.history()?
            .jobs
            .iter()
            .find(|job| job.id == id)
            .cloned()
            .ok_or_else(|| Fault::new("unknown_job", "unknown offline job"))
    }

    pub(super) fn list(&self) -> Result<JobList, Fault> {
        Ok(JobList {
            jobs: self.history()?.jobs.iter().map(Job::snapshot).collect(),
        })
    }

    pub(super) fn status(&self, id: &str) -> Result<JobSnapshot, Fault> {
        Ok(self.get(id)?.snapshot())
    }

    pub(super) async fn cancel(&self, id: &str) -> Result<JobSnapshot, Fault> {
        Ok(self.get(id)?.cancel().await)
    }

    pub(super) async fn shutdown(&self) {
        let current = {
            let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
            history.closed = true;
            history.jobs.front().cloned()
        };
        if let Some(job) = current {
            job.cancel().await;
        }
    }
}

#[tokio::test]
async fn retries_and_cancellation_are_scoped_to_the_retained_job() {
    let jobs = Jobs::default();
    let mut owner = None;
    let first = jobs
        .submit(Suite::Engine, "retry-1".into(), |stop, tx| {
            owner = Some((stop, tx));
            Ok(())
        })
        .ok()
        .unwrap();
    let (stop, tx) = owner.unwrap();
    let retry = |suite, id: &str| jobs.submit(suite, id.into(), |_, _| panic!("unexpected launch"));
    let code = |answer| {
        bleng_mcp::result::<JobSnapshot>(answer)
            .structured_content
            .unwrap()["error"]["code"]
            .clone()
    };
    assert_eq!(
        retry(Suite::Engine, "retry-1").ok().unwrap().job_id,
        first.job_id
    );
    assert_eq!(
        code(retry(Suite::Conformance, "retry-1")),
        "request_id_conflict"
    );
    assert_eq!(code(retry(Suite::Engine, "other")), "job_busy");
    assert_eq!(code(jobs.cancel("foreign").await), "unknown_job");
    assert!(!stop.is_cancelled());

    // Dropping a cancellation waiter must neither revoke the stop nor mark
    // the job cancelled before the owner confirms cleanup.
    tokio::select! {
        biased;
        _ = jobs.cancel(&first.job_id) => panic!("returned before cleanup"),
        () = stop.cancelled() => {}
        () = tokio::task::yield_now() => panic!("stop was not requested"),
    }
    assert_eq!(code(retry(Suite::Engine, "other")), "job_busy");
    tx.send_replace(State::Cancelled);
    let ended = retry(Suite::Engine, "retry-1").ok().unwrap();
    assert_eq!(ended.job_id, first.job_id);
    assert!(ended.state == State::Cancelled);
    assert!(jobs.cancel(&first.job_id).await.ok().unwrap().state == State::Cancelled);
    jobs.shutdown().await;
    assert_eq!(code(retry(Suite::Engine, "other")), "jobs_unavailable");
}

#[test]
fn history_is_newest_first_and_only_successful_submissions_evict() {
    let jobs = Jobs::default();
    let submit = |i: usize| {
        jobs.submit(Suite::Engine, i.to_string(), |_, tx| {
            tx.send_replace(State::Passed);
            Ok(())
        })
        .ok()
        .unwrap()
    };
    let oldest = submit(0);
    for i in 1..HISTORY_LIMIT {
        submit(i);
    }
    assert!(
        jobs.submit(Suite::Engine, "failed".into(), |_, _| {
            Err(Fault::new(
                "runner_unavailable",
                "offline runner unavailable",
            ))
        })
        .is_err()
    );
    assert_eq!(submit(0).job_id, oldest.job_id);
    let newest = submit(HISTORY_LIMIT);
    assert!(jobs.status(&oldest.job_id).is_err());
    let list = jobs.list().ok().unwrap();
    assert_eq!(list.jobs.len(), HISTORY_LIMIT);
    let value = serde_json::to_value(list).unwrap();
    assert_eq!(value["jobs"][0]["jobId"], newest.job_id);
    assert_eq!(value["jobs"][0]["requestId"], HISTORY_LIMIT.to_string());
    assert_eq!(value["jobs"][0]["rfEvidence"], false);
    assert_eq!(value["jobs"][HISTORY_LIMIT - 1]["requestId"], "1");
}

#[test]
fn invalid_request_ids_and_lost_owners_fail_closed() {
    let jobs = Jobs::default();
    for id in ["", " ", "a/b", &"x".repeat(65)] {
        let answer = jobs.submit(Suite::Engine, id.into(), |_, _| {
            panic!("invalid ID admitted")
        });
        assert_eq!(
            bleng_mcp::result(answer).structured_content.unwrap()["error"]["code"],
            "invalid_request_id"
        );
    }
    let lost = jobs
        .submit(Suite::Engine, "x".repeat(64), |_, _| Ok(()))
        .ok()
        .unwrap();
    assert!(lost.state == State::CleanupUnconfirmed);
    let blocked = jobs.submit(Suite::Engine, "next".into(), |_, _| {
        panic!("lost owner ignored")
    });
    assert_eq!(
        bleng_mcp::result(blocked).structured_content.unwrap()["error"]["code"],
        "cleanup_unconfirmed"
    );
}
