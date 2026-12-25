//! In-process scene driver: run a host-owned plan against the window's pinned surface.
//!
//! A scene is a JSON plan executed inside the real Tauri window. Two surface modes share
//! one driver:
//!
//! * `dashboard` (default) — drives the desktop/legacy dashboard (`tests/scenes/*.json`).
//! * `harness` — switches the page to `<SceneHarness />` (`frontends/dashboard/src/sceneHarness/`)
//!   and executes the exact 18-scene managed RF vocabulary shared with React Native
//!   (`wait`, `waitAny`, `still`, `tap`, `tapWhen`, `tapUntil`, `read`, `setText`,
//!   `activate`, `answerAlert`, `background`, `handoff`).
//!
//! One run writes one receipt: the plan, every step with its observation and timing,
//! the supervisor's resource snapshot and a single verdict. Exit code is 0 for `passed`,
//! 1 for `failed`, 2 for a plan that never ran.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager, Runtime, Webview};

/// How often a `wait` re-reads the surface.
const POLL: Duration = Duration::from_millis(50);
/// How long one `eval_with_callback` may take before the page is treated as unresponsive.
const EVAL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the driver waits for the webview to exist at all.
const WEBVIEW_WAIT: Duration = Duration::from_millis(15_000);
/// One evaluation attempt's own bound.
const EVAL_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(2_000);
const DEFAULT_STEP_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_MAX_TAPS: usize = 40;
/// The launch must name the fixture's coordination directory for a `handoff` step to act.
const HANDOFF_ENV: &str = "BLENG_SCENE_COORDINATION";
/// Where a launch without that variable hands off instead: a directory beside the scene receipt, so
/// a host that can only read the app's container can still serve the request.
const HANDOFF_DIR_NAME: &str = "handoff";
/// How long an acknowledged handoff may take.
const HANDOFF_ACK_TIMEOUT: Duration = Duration::from_secs(60);
/// The closed action vocabulary, embedded at compile time from the file the plan validator
/// (`tools/scenes/plan_schema.py`) reads too.
const HANDOFF_VOCABULARY: &str = include_str!("../../../scenes/spec/handoffs.json");

#[derive(Debug, Deserialize)]
struct Vocabulary {
    actions: Vec<VocabularyEntry>,
}

#[derive(Debug, Deserialize)]
struct VocabularyEntry {
    name: String,
    #[serde(default)]
    acked: bool,
}

fn vocabulary() -> &'static Vocabulary {
    static VOCABULARY: OnceLock<Vocabulary> = OnceLock::new();
    VOCABULARY.get_or_init(|| {
        serde_json::from_str(HANDOFF_VOCABULARY)
            .expect("tests/scenes/spec/handoffs.json is a handoff vocabulary")
    })
}

/// Whether this action is in the vocabulary, and whether the fixture acknowledges it.
fn handoff(action: &str) -> Option<bool> {
    vocabulary()
        .actions
        .iter()
        .find(|entry| entry.name == action)
        .map(|entry| entry.acked)
}

/// The webview label `tauri.conf.json` declares.
const WINDOW_LABEL: &str = "main";
const STATUS_ID: &str = "run-status";

fn default_step_timeout_ms() -> u64 {
    DEFAULT_STEP_TIMEOUT_MS
}

fn default_max_taps() -> usize {
    DEFAULT_MAX_TAPS
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    #[default]
    Dashboard,
    Harness,
}

/// One scene plan.
#[derive(Debug, Deserialize)]
pub struct Plan {
    /// Scene identity, written into the receipt.
    pub scene: String,
    /// Which React surface this plan targets (`dashboard` or `harness`).
    #[serde(default)]
    pub mode: SurfaceMode,
    /// Optional run identifier stamped into the receipt (used by iOS/Android managed lanes).
    #[serde(default)]
    pub run_id: Option<String>,
    /// Use monotonic `<seq:03>-<action>.req`/`.ack` handoffs and let the app remove both files
    /// upon consumption (required on physical iOS where `devicectl` has no file-delete command).
    #[serde(default)]
    pub sequenced_handoffs: bool,
    /// Default budget for one step.
    #[serde(default = "default_step_timeout_ms")]
    pub step_timeout_ms: u64,
    pub steps: Vec<Step>,
}

struct RunState {
    handoff_seq: u32,
    in_background: bool,
    sequenced_handoffs: bool,
    run_id: Option<String>,
}

/// A conjunction predicate over one `data-testid` element (or the `run-status` projection).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Condition {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub exists: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub equals: Option<String>,
    #[serde(default)]
    pub contains: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default, rename = "labelContains")]
    pub label_contains: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub status: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub count: Option<usize>,
    #[serde(default)]
    pub min_count: Option<usize>,
}

/// Element selector shared by `tap`, `tapWhen`, and `tapUntil`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TapTarget {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub within: Option<String>,
    #[serde(default)]
    pub within_text: Option<String>,
}

/// Optional per-step timeout budget (`timeout_ms` takes precedence over `timeout` seconds).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct StepBudget {
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub timeout: Option<f64>,
}

impl StepBudget {
    fn resolve(self, default_ms: u64) -> Duration {
        if let Some(ms) = self.timeout_ms {
            return Duration::from_millis(ms);
        }
        if let Some(secs) = self.timeout
            && secs.is_finite()
            && secs >= 0.0
        {
            return Duration::from_millis((secs * 1000.0).round() as u64);
        }
        Duration::from_millis(default_ms)
    }

    fn explicit_ms(self) -> Option<u64> {
        self.timeout_ms.or_else(|| {
            self.timeout
                .filter(|secs| secs.is_finite() && *secs >= 0.0)
                .map(|secs| (secs * 1000.0).round() as u64)
        })
    }
}

/// One step in either the legacy dashboard vocabulary or the shared 18-scene RN/Tauri vocabulary.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Step {
    #[serde(rename = "wait")]
    Wait {
        #[serde(flatten)]
        condition: Condition,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "waitAny")]
    WaitAny {
        any: Vec<Condition>,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "still")]
    Still {
        #[serde(flatten)]
        condition: Condition,
        #[serde(rename = "for")]
        for_seconds: f64,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "tap")]
    Tap {
        #[serde(flatten)]
        target: TapTarget,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "tapWhen")]
    TapWhen {
        #[serde(flatten)]
        target: TapTarget,
        when: Condition,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "tapUntil")]
    TapUntil {
        #[serde(flatten)]
        target: TapTarget,
        until: Condition,
        #[serde(default = "default_max_taps", rename = "maxTaps")]
        max_taps: usize,
        #[serde(default)]
        advance: Option<String>,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "type")]
    Type {
        id: String,
        text: String,
        #[serde(default)]
        within: Option<String>,
        #[serde(default)]
        within_text: Option<String>,
    },
    #[serde(rename = "setText")]
    SetText {
        id: String,
        text: String,
        #[serde(default)]
        within: Option<String>,
        #[serde(default)]
        within_text: Option<String>,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "read")]
    Read {
        id: String,
        #[serde(default)]
        contains: Option<String>,
        #[serde(default)]
        optional: bool,
        #[serde(rename = "as", default)]
        label: Option<String>,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "sleep")]
    Sleep { ms: u64 },
    #[serde(rename = "handoff")]
    Handoff {
        action: String,
        #[serde(default)]
        payload: Option<Value>,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "background")]
    Background {
        #[serde(rename = "for")]
        for_seconds: f64,
        #[serde(flatten)]
        budget: StepBudget,
    },
    #[serde(rename = "activate")]
    Activate {},
    #[serde(rename = "answerAlert")]
    AnswerAlert {
        #[serde(default)]
        rules: Vec<Value>,
        #[serde(default)]
        required: Option<bool>,
    },
}

impl Step {
    fn name(&self) -> &'static str {
        match self {
            Self::Wait { .. } => "wait",
            Self::WaitAny { .. } => "waitAny",
            Self::Still { .. } => "still",
            Self::Tap { .. } => "tap",
            Self::TapWhen { .. } => "tapWhen",
            Self::TapUntil { .. } => "tapUntil",
            Self::Type { .. } => "type",
            Self::SetText { .. } => "setText",
            Self::Read { .. } => "read",
            Self::Sleep { .. } => "sleep",
            Self::Handoff { .. } => "handoff",
            Self::Background { .. } => "background",
            Self::Activate { .. } => "activate",
            Self::AnswerAlert { .. } => "answerAlert",
        }
    }
}

#[derive(Debug, Serialize)]
struct StepRecord {
    index: usize,
    op: &'static str,
    step: Value,
    ok: bool,
    elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
}

/// Reads and validates one plan file.
pub fn read_plan(path: &Path) -> Result<Plan, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read the plan {}: {error}", path.display()))?;
    parse_plan(&text).map_err(|detail| format!("{}: {detail}", path.display()))
}

/// Returns true when `id` is a safe single-segment receipt filename token.
pub fn is_valid_run_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Parses and validates one plan.
pub fn parse_plan(text: &str) -> Result<Plan, String> {
    let plan: Plan =
        serde_json::from_str(text).map_err(|error| format!("cannot parse the plan: {error}"))?;
    if plan.scene.trim().is_empty() {
        return Err("plan `scene` must not be empty".to_owned());
    }
    if let Some(run_id) = plan.run_id.as_deref()
        && !is_valid_run_id(run_id)
    {
        return Err(format!(
            "plan `run_id` {run_id:?} must be a safe non-empty filename token"
        ));
    }
    for (index, step) in plan.steps.iter().enumerate() {
        match step {
            Step::Wait { condition, .. } if condition.id.trim().is_empty() => {
                return Err(format!("step {index}: `wait` needs an `id`"));
            }
            Step::WaitAny { any, .. } if any.is_empty() => {
                return Err(format!("step {index}: `waitAny` needs a non-empty `any`"));
            }
            Step::WaitAny { any, .. } if any.iter().any(|c| c.id.trim().is_empty()) => {
                return Err(format!(
                    "step {index}: every `waitAny` branch needs an `id`"
                ));
            }
            Step::Still { condition, .. } if condition.id.trim().is_empty() => {
                return Err(format!("step {index}: `still` needs an `id`"));
            }
            Step::Still { for_seconds, .. } if !for_seconds.is_finite() || *for_seconds <= 0.0 => {
                return Err(format!("step {index}: `still` needs a positive `for`"));
            }
            Step::Tap {
                target:
                    TapTarget {
                        id: None,
                        text: None,
                        ..
                    },
                ..
            }
            | Step::TapWhen {
                target:
                    TapTarget {
                        id: None,
                        text: None,
                        ..
                    },
                ..
            }
            | Step::TapUntil {
                target:
                    TapTarget {
                        id: None,
                        text: None,
                        ..
                    },
                ..
            } => {
                return Err(format!(
                    "step {index}: `{}` needs an `id` or a `text`",
                    step.name()
                ));
            }
            Step::TapWhen { when, .. } if when.id.trim().is_empty() => {
                return Err(format!("step {index}: `tapWhen` `when` needs an `id`"));
            }
            Step::TapUntil { until, .. } if until.id.trim().is_empty() => {
                return Err(format!("step {index}: `tapUntil` `until` needs an `id`"));
            }
            Step::TapUntil { max_taps, .. } if *max_taps == 0 => {
                return Err(format!("step {index}: `tapUntil` needs `maxTaps >= 1`"));
            }
            Step::Type { id, .. } | Step::SetText { id, .. } | Step::Read { id, .. }
                if id.trim().is_empty() =>
            {
                return Err(format!("step {index}: `{}` needs an `id`", step.name()));
            }
            Step::Handoff { action, .. } if action.trim().is_empty() => {
                return Err(format!("step {index}: `handoff` needs its `action`"));
            }
            Step::Handoff { action, .. } if handoff(action).is_none() => {
                return Err(format!(
                    "step {index}: `handoff` action {action:?} is not in the vocabulary"
                ));
            }
            Step::Background { for_seconds, .. }
                if !for_seconds.is_finite() || *for_seconds <= 0.0 =>
            {
                return Err(format!("step {index}: `background` needs a positive `for`"));
            }
            _ => {}
        }
    }
    Ok(plan)
}

/// Runs one plan and writes its receipt. Returns the process exit code.
pub async fn run<R: Runtime>(app: &AppHandle<R>, plan: &Plan, receipt_path: &Path) -> i32 {
    let started = Instant::now();
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();

    let mut records = Vec::new();
    let mut observations = Map::new();
    let mut failure = None;

    match wait_for_webview(app).await {
        Ok(webview) => {
            if plan.mode == SurfaceMode::Harness
                && let Err(detail) = switch_surface_mode(&webview, "harness").await
            {
                failure = Some(detail);
            }
            if failure.is_none() {
                let handoff_dir = resolve_container_handoff_dir(receipt_path);
                if let Some(dir) = &handoff_dir {
                    let _ = std::fs::remove_dir_all(dir);
                }
                let mut state = RunState {
                    handoff_seq: 0,
                    in_background: false,
                    sequenced_handoffs: plan.sequenced_handoffs,
                    run_id: plan.run_id.clone(),
                };
                let mut index = 0usize;
                while index < plan.steps.len() {
                    let step = &plan.steps[index];
                    let began = Instant::now();
                    // Coalesce `[Background, Handoff(action)*, Activate?]` into one compound
                    // host-orchestrated background request on both iOS and Android so the host
                    // performs the dwell, emits any BLE notification while the app is genuinely
                    // backgrounded (with settle margin), and returns the app to the foreground
                    // without racing suspended mobile timers.
                    if let Step::Background {
                        for_seconds,
                        budget: step_budget,
                    } = step
                    {
                        let mut after_dwell: Vec<String> = Vec::new();
                        let mut consumed_end = index + 1;
                        let mut max_coalesced_ms: u64 = 0;
                        while let Some(next_step) = plan.steps.get(consumed_end) {
                            match next_step {
                                Step::Handoff {
                                    action,
                                    payload: None,
                                    budget: h_budget,
                                } if action == "publish" => {
                                    after_dwell.push(action.clone());
                                    if let Some(ms) = h_budget.explicit_ms() {
                                        max_coalesced_ms = max_coalesced_ms.max(ms);
                                    }
                                    consumed_end += 1;
                                }
                                Step::Activate {} => {
                                    after_dwell.push("activate".to_owned());
                                    consumed_end += 1;
                                    break;
                                }
                                _ => break,
                            }
                        }
                        if !after_dwell.is_empty() {
                            let floor_ms = ((*for_seconds + 45.0) * 1000.0).round() as u64;
                            let budget = step_budget
                                .resolve(floor_ms)
                                .max(Duration::from_millis(floor_ms))
                                .max(Duration::from_millis(max_coalesced_ms));
                            let payload = json!({
                                "seconds": for_seconds,
                                "after_dwell": after_dwell,
                            });
                            match execute_handoff(
                                "background",
                                Some(&payload),
                                handoff_dir.as_deref(),
                                &mut state,
                                budget,
                            )
                            .await
                            {
                                Ok(observed) => {
                                    let elapsed_secs = began.elapsed().as_secs_f64();
                                    state.in_background =
                                        !after_dwell.iter().any(|a| a == "activate");
                                    records.push(StepRecord {
                                        index,
                                        op: step.name(),
                                        step: serde_json::to_value(step).unwrap_or(Value::Null),
                                        ok: true,
                                        elapsed_ms: elapsed_millis(began),
                                        observed: Some(json!({
                                            "background": format!("not-foreground for={elapsed_secs:.2}s"),
                                            "handoff": observed,
                                        })),
                                        failure: None,
                                    });
                                    for follow_idx in (index + 1)..consumed_end {
                                        let follow_step = &plan.steps[follow_idx];
                                        let follow_obs = match follow_step {
                                            Step::Handoff { action, .. } => json!({
                                                "action": action,
                                                "acknowledged": true,
                                                "compound_background": true,
                                            }),
                                            Step::Activate {} => {
                                                let visibility = eval(
                                                    &webview,
                                                    "(() => ({ visibility: document.visibilityState ?? 'unknown' }))()"
                                                        .to_owned(),
                                                )
                                                .await
                                                .ok()
                                                .and_then(|v| {
                                                    v.get("visibility")
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned)
                                                })
                                                .unwrap_or_else(|| "unknown".to_owned());
                                                json!({
                                                    "active": true,
                                                    "visibility": visibility,
                                                    "compound_background": true,
                                                })
                                            }
                                            _ => Value::Null,
                                        };
                                        records.push(StepRecord {
                                            index: follow_idx,
                                            op: follow_step.name(),
                                            step: serde_json::to_value(follow_step)
                                                .unwrap_or(Value::Null),
                                            ok: true,
                                            elapsed_ms: 0,
                                            observed: Some(follow_obs),
                                            failure: None,
                                        });
                                    }
                                    index = consumed_end;
                                    continue;
                                }
                                Err(step_failure) => {
                                    let detail = truncate(&step_failure.detail, 600);
                                    records.push(StepRecord {
                                        index,
                                        op: step.name(),
                                        step: serde_json::to_value(step).unwrap_or(Value::Null),
                                        ok: false,
                                        elapsed_ms: elapsed_millis(began),
                                        observed: step_failure.observed,
                                        failure: Some(detail.clone()),
                                    });
                                    failure = Some(detail);
                                    break;
                                }
                            }
                        }
                    }
                    match run_step(
                        &webview,
                        plan.mode,
                        &mut state,
                        step,
                        plan.step_timeout_ms,
                        handoff_dir.as_deref(),
                    )
                    .await
                    {
                        Ok(outcome) => {
                            if let Some((label, value)) = outcome.record {
                                observations.insert(label, value);
                            }
                            records.push(StepRecord {
                                index,
                                op: step.name(),
                                step: serde_json::to_value(step).unwrap_or(Value::Null),
                                ok: true,
                                elapsed_ms: elapsed_millis(began),
                                observed: outcome.observed,
                                failure: None,
                            });
                        }
                        Err(step_failure) => {
                            let detail = truncate(&step_failure.detail, 600);
                            records.push(StepRecord {
                                index,
                                op: step.name(),
                                step: serde_json::to_value(step).unwrap_or(Value::Null),
                                ok: false,
                                elapsed_ms: elapsed_millis(began),
                                observed: step_failure.observed,
                                failure: Some(detail.clone()),
                            });
                            failure = Some(detail);
                            break;
                        }
                    }
                    index += 1;
                }
            }
        }
        Err(detail) => failure = Some(detail),
    }

    // Releasing the owner is part of the scene, not an exit detail: the receipt carries
    // the snapshot that proves the platform's native resources reached zero. Bound the wait so a
    // wedged native teardown still publishes a failed receipt instead of hanging forever.
    let resources = match tokio::time::timeout(
        Duration::from_secs(10),
        tauri_plugin_bleng::shutdown(app),
    )
    .await
    {
        Ok(Ok(snapshot)) => {
            let leaked: Vec<String> = snapshot
                .iter()
                .filter(|(_, count)| **count != 0)
                .map(|(name, count)| format!("{name}={count}"))
                .collect();
            if !leaked.is_empty() && failure.is_none() {
                failure = Some(format!(
                    "native resources remained nonzero after shutdown: {}",
                    leaked.join(", ")
                ));
            }
            Some(snapshot)
        }
        Ok(Err(error)) => {
            if failure.is_none() {
                failure = Some(format!("the owner did not retire cleanly: {error}"));
            }
            None
        }
        Err(_) => {
            if failure.is_none() {
                failure = Some("the owner did not retire within 10s".to_owned());
            }
            None
        }
    };

    let verdict = if failure.is_none() {
        "passed"
    } else {
        "failed"
    };
    let receipt = json!({
        "schema_version": 1,
        "driver": "tauri",
        "mode": match plan.mode {
            SurfaceMode::Dashboard => "dashboard",
            SurfaceMode::Harness => "harness",
        },
        "scene": plan.scene,
        "run_id": plan.run_id,
        "verdict": verdict,
        "started_at_ms": started_at,
        "duration_ms": elapsed_millis(started),
        "steps": records,
        "observations": observations,
        "resources": resources,
        "failure": failure,
    });

    match write_receipt(receipt_path, &receipt) {
        Ok(()) => {}
        Err(detail) => {
            eprintln!("scene {}: {detail}", plan.scene);
            return 2;
        }
    }

    println!(
        "scene {}: {verdict} ({} step(s), {} ms) — {}",
        plan.scene,
        records.len(),
        elapsed_millis(started),
        receipt_path.display()
    );
    if let Some(detail) = &failure {
        eprintln!("scene {}: {detail}", plan.scene);
        return 1;
    }
    0
}

async fn switch_surface_mode<R: Runtime>(webview: &Webview<R>, mode: &str) -> Result<(), String> {
    let mode_js = js_string(mode);
    // Reset the React `<SceneHarness />` instance once at the start of every harness run and
    // wait for the new epoch to commit so a batched session never races against stale DOM from
    // the previous scene.
    let mut target_epoch: Option<u64> = None;
    if mode == "harness" {
        if let Ok(answer) = eval_action(
            webview,
            "(() => { window.__BLENG_SCENE_HARNESS__ = true; \
              if (typeof window.__BLENG_RESET_HARNESS__ === 'function') { \
                const next = window.__BLENG_RESET_HARNESS__(); \
                return { reset: true, targetEpoch: typeof next === 'number' ? next : null }; \
              } return { reset: false, targetEpoch: null }; })()"
                .to_owned(),
        )
        .await
        {
            target_epoch = answer.get("targetEpoch").and_then(Value::as_u64);
        }
    }
    let epoch_guard = match target_epoch {
        Some(epoch) => format!("((window.__BLENG_HARNESS_EPOCH__ ?? 0) >= {epoch})"),
        None => "true".to_owned(),
    };
    let script = format!(
        "(() => {{ window.__BLENG_SCENE_HARNESS__ = ({mode_js} === 'harness'); \
         if (typeof window.__BLENG_SET_MODE__ === 'function') {{ \
           window.__BLENG_SET_MODE__({mode_js}); \
         }} else {{ \
           window.dispatchEvent(new CustomEvent('bleng:set-mode', {{ detail: {{ mode: {mode_js} }} }})); \
         }} \
         const ready = ({mode_js} !== 'harness') || ({epoch_guard} && Boolean(document.querySelector('[data-testid=\"formal-host-title\"]'))); \
         return {{ switched: true, ready: ready, mode: {mode_js} }}; }})()"
    );
    let deadline = Instant::now() + WEBVIEW_WAIT;
    loop {
        let answer = eval(webview, script.clone()).await?;
        if answer.get("ready").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the webview never mounted the {mode:?} surface within {:?}",
                WEBVIEW_WAIT
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

fn resolve_container_handoff_dir(receipt_path: &Path) -> Option<PathBuf> {
    if std::env::var_os(HANDOFF_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    receipt_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.join(HANDOFF_DIR_NAME))
}

fn write_receipt(path: &Path, receipt: &Value) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let mut text = serde_json::to_string_pretty(receipt)
        .map_err(|error| format!("cannot serialize the receipt: {error}"))?;
    text.push('\n');
    let pending = match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if !extension.is_empty() => path.with_extension(format!("{extension}.tmp")),
        _ => path.with_extension("tmp"),
    };
    std::fs::write(&pending, text)
        .map_err(|error| format!("cannot write {}: {error}", pending.display()))?;
    std::fs::rename(&pending, path)
        .map_err(|error| format!("cannot publish {}: {error}", path.display()))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn write_plan_error(path: &Path, scene: &str, run_id: Option<&str>, detail: &str) {
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    let mut receipt = json!({
        "schema_version": 1,
        "driver": "tauri",
        "scene": scene,
        "verdict": "plan-error",
        "started_at_ms": started_at,
        "duration_ms": 0,
        "steps": [],
        "observations": {},
        "resources": null,
        "failure": detail,
    });
    if let (Some(id), Some(obj)) = (run_id, receipt.as_object_mut()) {
        obj.insert("run_id".to_owned(), Value::String(id.to_owned()));
    }
    if let Err(error) = write_receipt(path, &receipt) {
        eprintln!("scene {scene}: {error}");
    }
}

async fn wait_for_webview<R: Runtime>(app: &AppHandle<R>) -> Result<Webview<R>, String> {
    let deadline = Instant::now() + WEBVIEW_WAIT;
    loop {
        if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
            return Ok(window.as_ref().clone());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the window {WINDOW_LABEL:?} never exposed a webview"
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

struct Outcome {
    observed: Option<Value>,
    record: Option<(String, Value)>,
}

struct StepFailure {
    detail: String,
    observed: Option<Value>,
}

impl StepFailure {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            observed: None,
        }
    }

    fn with_observed(detail: impl Into<String>, observed: Value) -> Self {
        Self {
            detail: detail.into(),
            observed: Some(observed),
        }
    }
}

impl From<&str> for StepFailure {
    fn from(detail: &str) -> Self {
        Self::new(detail)
    }
}

impl From<String> for StepFailure {
    fn from(detail: String) -> Self {
        Self::new(detail)
    }
}

async fn wait_condition<R: Runtime>(
    webview: &Webview<R>,
    condition: &Condition,
    budget: Duration,
) -> Result<Value, StepFailure> {
    let deadline = Instant::now() + budget;
    let mut last = eval(webview, query_script(&condition.id)).await?;
    loop {
        if condition_matches(&last, condition) {
            return Ok(last);
        }
        if Instant::now() >= deadline {
            return Err(StepFailure::with_observed(
                format!(
                    "`{}` did not match within {} ms: expected {}; last read {}",
                    condition.id,
                    budget.as_millis(),
                    describe_condition(condition),
                    truncate(&last.to_string(), 400)
                ),
                last,
            ));
        }
        tokio::time::sleep(POLL).await;
        last = eval(webview, query_script(&condition.id)).await?;
    }
}

async fn tap_with_retry<R: Runtime>(
    webview: &Webview<R>,
    target: &TapTarget,
    budget: Duration,
) -> Result<Value, StepFailure> {
    let selector = target.id.as_deref().map(css_attr_selector);
    let script = tap_script(
        selector.as_deref(),
        target.text.as_deref(),
        target.within.as_deref(),
        target.within_text.as_deref(),
    );
    let deadline = Instant::now() + budget;
    loop {
        let value = eval_action(webview, script.clone()).await?;
        if value.get("clicked").and_then(Value::as_bool) == Some(true) {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(StepFailure::with_observed(
                format!(
                    "`tap` {} did not click anything: {}",
                    describe_tap(
                        target.id.as_deref(),
                        target.text.as_deref(),
                        target.within.as_deref(),
                    ),
                    truncate(&value.to_string(), 400)
                ),
                value,
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn execute_handoff(
    action: &str,
    payload: Option<&Value>,
    handoff_dir: Option<&Path>,
    state: &mut RunState,
    budget: Duration,
) -> Result<Value, StepFailure> {
    let Some(acked) = handoff(action) else {
        return Err(StepFailure::new(format!(
            "unknown `handoff` action {action:?}"
        )));
    };
    let directory = match std::env::var_os(HANDOFF_ENV).filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => handoff_dir.map(Path::to_path_buf).ok_or_else(|| {
            StepFailure::new(format!(
                "`handoff` {action} needs {HANDOFF_ENV} or a scene receipt path: the \
                 launch names the fixture's coordination directory"
            ))
        })?,
    };
    std::fs::create_dir_all(&directory).map_err(|error| {
        StepFailure::new(format!("cannot create {}: {error}", directory.display()))
    })?;
    let (path, ack) = if state.sequenced_handoffs {
        state.handoff_seq += 1;
        let seq = state.handoff_seq;
        (
            directory.join(format!("{seq:03}-{action}.req")),
            directory.join(format!("{seq:03}-{action}.ack")),
        )
    } else {
        (
            directory.join(action),
            directory.join(format!("{action}-applied")),
        )
    };
    if acked {
        let _ = std::fs::remove_file(&ack);
    }
    let content = match (payload, state.run_id.as_deref()) {
        (Some(Value::Object(map)), Some(run_id)) => {
            let mut enriched = map.clone();
            enriched.insert("run_id".to_owned(), Value::String(run_id.to_owned()));
            format!("{}\n", Value::Object(enriched))
        }
        (Some(value), _) => format!("{value}\n"),
        (None, Some(run_id)) => format!("{}\n", json!({ "run_id": run_id })),
        (None, None) => "ready\n".to_owned(),
    };
    let tmp = path.with_extension("req.tmp");
    std::fs::write(&tmp, content.as_bytes())
        .map_err(|error| StepFailure::new(format!("cannot write {}: {error}", tmp.display())))?;
    std::fs::rename(&tmp, &path)
        .map_err(|error| StepFailure::new(format!("cannot rename {}: {error}", path.display())))?;
    if acked {
        let deadline = Instant::now() + budget;
        while !ack.is_file() {
            if Instant::now() >= deadline {
                let _ = std::fs::remove_file(&path);
                return Err(StepFailure::new(format!(
                    "`handoff` {action} was never acknowledged ({} missing)",
                    ack.display()
                )));
            }
            tokio::time::sleep(POLL).await;
        }
        let _ = std::fs::remove_file(&ack);
        if state.sequenced_handoffs {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(json!({
        "action": action,
        "path": path.display().to_string(),
        "acknowledged": acked,
    }))
}

async fn read_status_counter<R: Runtime>(
    webview: &Webview<R>,
    key: &str,
) -> Result<Option<i64>, StepFailure> {
    let surface = eval(webview, query_script(STATUS_ID)).await?;
    let text = surface
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let parsed = parse_run_status(text);
    Ok(parsed.get(key).and_then(|value| value.parse::<i64>().ok()))
}

async fn run_step<R: Runtime>(
    webview: &Webview<R>,
    mode: SurfaceMode,
    state: &mut RunState,
    step: &Step,
    default_timeout_ms: u64,
    handoff_dir: Option<&Path>,
) -> Result<Outcome, StepFailure> {
    match step {
        Step::Wait { condition, budget } => {
            if condition.id.trim().is_empty() {
                return Err("`wait` needs an `id`".into());
            }
            let fallback_ms = match mode {
                SurfaceMode::Dashboard => 0,
                SurfaceMode::Harness => default_timeout_ms,
            };
            let observed = wait_condition(webview, condition, budget.resolve(fallback_ms)).await?;
            Ok(Outcome {
                observed: Some(observed),
                record: None,
            })
        }
        Step::WaitAny { any, budget } => {
            let budget = budget.resolve(default_timeout_ms);
            let deadline = Instant::now() + budget;
            let mut last = Vec::new();
            loop {
                last.clear();
                for (branch_index, condition) in any.iter().enumerate() {
                    let surface = eval(webview, query_script(&condition.id)).await?;
                    if condition_matches(&surface, condition) {
                        return Ok(Outcome {
                            observed: Some(json!({
                                "waitAny": branch_index.to_string(),
                                "matched_branch": branch_index,
                                "observed": surface,
                            })),
                            record: None,
                        });
                    }
                    last.push(surface);
                }
                if Instant::now() >= deadline {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`waitAny` matched none of {} branches within {} ms",
                            any.len(),
                            budget.as_millis()
                        ),
                        Value::Array(last),
                    ));
                }
                tokio::time::sleep(POLL).await;
            }
        }
        Step::Still {
            condition,
            for_seconds,
            budget,
        } => {
            let fallback_ms = match mode {
                SurfaceMode::Dashboard => 0,
                SurfaceMode::Harness => default_timeout_ms,
            };
            let entry_budget = budget.resolve(fallback_ms);
            let entry_deadline = Instant::now() + entry_budget;
            let mut last = eval(webview, query_script(&condition.id)).await?;
            while !condition_matches(&last, condition) {
                if Instant::now() >= entry_deadline {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`still` on `{}` never matched within {} ms: expected {}; observed {}",
                            condition.id,
                            entry_budget.as_millis(),
                            describe_condition(condition),
                            truncate(&last.to_string(), 400)
                        ),
                        last,
                    ));
                }
                tokio::time::sleep(POLL).await;
                last = eval(webview, query_script(&condition.id)).await?;
            }
            let hold = Duration::from_millis((*for_seconds * 1000.0).round() as u64);
            let hold_start = Instant::now();
            let deadline = hold_start + hold;
            loop {
                if !condition_matches(&last, condition) {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`still` on `{}` broke before {} ms: expected {}; observed {}",
                            condition.id,
                            hold.as_millis(),
                            describe_condition(condition),
                            truncate(&last.to_string(), 400)
                        ),
                        last,
                    ));
                }
                if Instant::now() >= deadline {
                    let held_secs = hold_start.elapsed().as_secs_f64();
                    return Ok(Outcome {
                        observed: Some(json!({
                            "still": format!("held for={held_secs:.2}s"),
                            "observed": last,
                        })),
                        record: None,
                    });
                }
                tokio::time::sleep(POLL).await;
                last = eval(webview, query_script(&condition.id)).await?;
            }
        }
        Step::Tap { target, budget } => {
            let fallback_ms = match mode {
                SurfaceMode::Dashboard => 0,
                SurfaceMode::Harness => default_timeout_ms,
            };
            let value = tap_with_retry(webview, target, budget.resolve(fallback_ms)).await?;
            Ok(Outcome {
                observed: Some(value),
                record: None,
            })
        }
        Step::TapWhen {
            target,
            when,
            budget,
        } => {
            let budget = budget.resolve(default_timeout_ms);
            let started = Instant::now();
            wait_condition(webview, when, budget).await?;
            let remaining = budget.saturating_sub(started.elapsed());
            let value = tap_with_retry(webview, target, remaining).await?;
            Ok(Outcome {
                observed: Some(value),
                record: None,
            })
        }
        Step::TapUntil {
            target,
            until,
            max_taps,
            advance,
            budget,
        } => {
            let budget = budget.resolve(default_timeout_ms);
            let deadline = Instant::now() + budget;
            let baseline = match advance.as_deref() {
                Some(key) => read_status_counter(webview, key).await?.unwrap_or(0),
                None => 0,
            };
            let mut taps = 0usize;
            if advance.is_none() {
                let initial = eval(webview, query_script(&until.id)).await?;
                if condition_matches(&initial, until) {
                    return Ok(Outcome {
                        observed: Some(format_tap_until_observed(&until.id, 0, &initial)),
                        record: None,
                    });
                }
            }
            let selector = target.id.as_deref().map(css_attr_selector);
            let tap_js = tap_script(
                selector.as_deref(),
                target.text.as_deref(),
                target.within.as_deref(),
                target.within_text.as_deref(),
            );
            let mut last_until = Value::Null;
            let mut exhausted_at: Option<Instant> = None;
            loop {
                if Instant::now() >= deadline {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`tapUntil` {} did not satisfy `{}` within {} ms ({taps} tap(s))",
                            describe_tap(
                                target.id.as_deref(),
                                target.text.as_deref(),
                                target.within.as_deref(),
                            ),
                            until.id,
                            budget.as_millis()
                        ),
                        last_until,
                    ));
                }
                let mut previous_counter = baseline;
                if taps < *max_taps {
                    if let Some(key) = advance.as_deref() {
                        previous_counter =
                            read_status_counter(webview, key).await?.unwrap_or(baseline);
                    }
                    let tapped = eval_action(webview, tap_js.clone()).await?;
                    if tapped.get("clicked").and_then(Value::as_bool) == Some(true) {
                        taps += 1;
                        if let Some(key) = advance.as_deref() {
                            let settle_deadline =
                                (Instant::now() + Duration::from_secs(15)).min(deadline);
                            while Instant::now() < settle_deadline {
                                if read_status_counter(webview, key)
                                    .await?
                                    .is_some_and(|current| current > previous_counter)
                                {
                                    break;
                                }
                                tokio::time::sleep(POLL).await;
                            }
                        }
                    }
                } else if exhausted_at.is_none() {
                    exhausted_at = Some(Instant::now());
                }
                tokio::time::sleep(POLL).await;
                last_until = eval(webview, query_script(&until.id)).await?;
                let advanced = match advance.as_deref() {
                    Some(key) => {
                        taps > 0
                            && read_status_counter(webview, key)
                                .await?
                                .is_some_and(|current| current > baseline)
                    }
                    None => true,
                };
                if advanced && condition_matches(&last_until, until) {
                    return Ok(Outcome {
                        observed: Some(format_tap_until_observed(&until.id, taps, &last_until)),
                        record: None,
                    });
                }
                if let Some(since) = exhausted_at
                    && since.elapsed() >= Duration::from_millis(1_500)
                {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`tapUntil` {} exhausted maxTaps={} without matching `{}`",
                            describe_tap(
                                target.id.as_deref(),
                                target.text.as_deref(),
                                target.within.as_deref(),
                            ),
                            max_taps,
                            until.id,
                        ),
                        last_until,
                    ));
                }
            }
        }
        Step::Type {
            id,
            text,
            within,
            within_text,
        } => {
            let script = type_script(id, text, within.as_deref(), within_text.as_deref());
            let value = eval_action(webview, script).await?;
            if value.get("typed").and_then(Value::as_bool) != Some(true) {
                let scope = match within.as_deref() {
                    Some(scope) => format!(" inside `{scope}`"),
                    None => String::new(),
                };
                return Err(StepFailure::with_observed(
                    format!("`type` into `{id}`{scope} did not reach an input"),
                    value,
                ));
            }
            Ok(Outcome {
                observed: Some(value),
                record: None,
            })
        }
        Step::SetText {
            id,
            text,
            within,
            within_text,
            budget,
        } => {
            let budget = budget.resolve(default_timeout_ms);
            let deadline = Instant::now() + budget;
            let script = type_script(id, text, within.as_deref(), within_text.as_deref());
            loop {
                let value = eval_action(webview, script.clone()).await?;
                if value.get("typed").and_then(Value::as_bool) == Some(true) {
                    return Ok(Outcome {
                        observed: Some(value),
                        record: None,
                    });
                }
                if Instant::now() >= deadline {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`setText` into `{id}` did not reach an input within {} ms",
                            budget.as_millis()
                        ),
                        value,
                    ));
                }
                tokio::time::sleep(POLL).await;
            }
        }
        Step::Read {
            id,
            contains,
            optional,
            label,
            budget,
        } => {
            let record_label = label.as_deref().unwrap_or(id.as_str()).to_owned();
            let fallback_ms = match mode {
                SurfaceMode::Dashboard => 0,
                SurfaceMode::Harness => 1_500,
            };
            let budget = budget.resolve(fallback_ms);
            let deadline = Instant::now() + budget;
            loop {
                let value = eval(webview, query_script(id)).await?;
                if value.get("found").and_then(Value::as_bool) == Some(true) {
                    match contains.as_deref() {
                        Some(needle) => {
                            if let Some(text) = first_node_containing(&value, needle) {
                                return Ok(Outcome {
                                    observed: Some(value),
                                    record: Some((record_label, Value::String(text))),
                                });
                            }
                            if Instant::now() >= deadline {
                                if *optional {
                                    return Ok(Outcome {
                                        observed: Some(value),
                                        record: Some((record_label, Value::Null)),
                                    });
                                }
                                return Err(StepFailure::with_observed(
                                    format!("`read` found no `{id}` node containing {needle:?}"),
                                    value,
                                ));
                            }
                        }
                        None => {
                            let text = value
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            return Ok(Outcome {
                                observed: Some(value),
                                record: Some((record_label, Value::String(text))),
                            });
                        }
                    }
                } else if *optional || Instant::now() >= deadline {
                    if *optional {
                        return Ok(Outcome {
                            observed: Some(value),
                            record: Some((record_label, Value::Null)),
                        });
                    }
                    return Err(StepFailure::with_observed(
                        format!("`read` found no `{id}`"),
                        value,
                    ));
                }
                tokio::time::sleep(POLL).await;
            }
        }
        Step::Sleep { ms } => {
            tokio::time::sleep(Duration::from_millis(*ms)).await;
            Ok(Outcome {
                observed: None,
                record: None,
            })
        }
        Step::Handoff {
            action,
            payload,
            budget,
        } => {
            let budget = budget.resolve(HANDOFF_ACK_TIMEOUT.as_millis() as u64);
            let observed =
                execute_handoff(action, payload.as_ref(), handoff_dir, state, budget).await?;
            Ok(Outcome {
                observed: Some(observed),
                record: None,
            })
        }
        Step::Background {
            for_seconds,
            budget,
        } => {
            let started = Instant::now();
            let default_ms = ((for_seconds + 30.0) * 1000.0).round() as u64;
            let budget = budget.resolve(default_ms);
            let payload = json!({ "seconds": for_seconds });
            let observed =
                execute_handoff("background", Some(&payload), handoff_dir, state, budget).await?;
            state.in_background = true;
            let elapsed = started.elapsed().as_secs_f64();
            Ok(Outcome {
                observed: Some(json!({
                    "background": format!("not-foreground for={elapsed:.2}s"),
                    "handoff": observed,
                })),
                record: None,
            })
        }
        Step::Activate {} => {
            if state.in_background {
                let _ = execute_handoff("activate", None, handoff_dir, state, HANDOFF_ACK_TIMEOUT)
                    .await?;
                state.in_background = false;
            }
            let observed = eval(
                webview,
                "(() => ({ active: true, visibility: document.visibilityState }))()".to_owned(),
            )
            .await?;
            Ok(Outcome {
                observed: Some(observed),
                record: None,
            })
        }
        Step::AnswerAlert { rules, required } => {
            if *required == Some(true) {
                return Err(StepFailure::new(
                    "`answerAlert` with `required: true` cannot be answered from inside the WebView",
                ));
            }
            Ok(Outcome {
                observed: Some(json!({
                    "answered": false,
                    "rules": rules.len(),
                    "reason": "webview-driver",
                })),
                record: None,
            })
        }
    }
}

/// Formats a `tapUntil` observation in the exact `exists label=...` shape expected by
/// `tools/rf/driver.py::_advertisement()`.
fn format_tap_until_observed(until_id: &str, taps: usize, surface: &Value) -> Value {
    let text = surface
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let mut map = Map::new();
    map.insert(
        until_id.to_owned(),
        Value::String(format!("exists label={text}")),
    );
    map.insert("taps".to_owned(), Value::from(taps));
    map.insert("observed".to_owned(), surface.clone());
    Value::Object(map)
}

/// Parses a `run-status` projection (`key=value;key=value;...`) into its scalar map.
fn parse_run_status(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for part in text.split(';') {
        if let Some((key, value)) = part.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                map.insert(key.to_owned(), value.trim().to_owned());
            }
        }
    }
    map
}

fn condition_matches(value: &Value, condition: &Condition) -> bool {
    let found = value.get("found").and_then(Value::as_bool) == Some(true);
    if let Some(expected_exists) = condition.exists {
        if found != expected_exists {
            return false;
        }
        if !expected_exists {
            return true;
        }
    }
    if !surface_matches(
        value,
        condition.equals.as_deref(),
        condition.contains.as_deref(),
        condition.count,
        condition.min_count,
    ) {
        return false;
    }
    if (condition.label.is_some() || condition.label_contains.is_some())
        && !surface_matches(
            value,
            condition.label.as_deref(),
            condition.label_contains.as_deref(),
            None,
            None,
        )
    {
        return false;
    }
    if let Some(expected_enabled) = condition.enabled
        && value.get("enabled").and_then(Value::as_bool) != Some(expected_enabled)
    {
        return false;
    }
    if let Some(expected_value) = condition.value.as_deref()
        && value.get("value").and_then(Value::as_str) != Some(expected_value)
    {
        return false;
    }
    if let Some(expected_status) = condition.status.as_ref() {
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let actual = parse_run_status(text);
        for (key, expected) in expected_status {
            if actual.get(key).map(String::as_str) != Some(expected.as_str()) {
                return false;
            }
        }
    }
    true
}

fn surface_matches(
    value: &Value,
    equals: Option<&str>,
    contains: Option<&str>,
    count: Option<usize>,
    min_count: Option<usize>,
) -> bool {
    let nodes = value.get("count").and_then(Value::as_u64).unwrap_or(0);
    if let Some(expected) = count
        && nodes != expected as u64
    {
        return false;
    }
    if let Some(expected) = min_count
        && nodes < expected as u64
    {
        return false;
    }
    if count.is_none()
        && min_count.is_none()
        && value.get("found").and_then(Value::as_bool) != Some(true)
    {
        return false;
    }
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some(expected) = equals
        && text.trim() != expected
    {
        return false;
    }
    if let Some(needle) = contains
        && !text.contains(needle)
    {
        return false;
    }
    true
}

fn describe_condition(condition: &Condition) -> String {
    let mut parts = Vec::new();
    if let Some(exists) = condition.exists {
        parts.push(format!("exists == {exists}"));
    }
    if let Some(enabled) = condition.enabled {
        parts.push(format!("enabled == {enabled}"));
    }
    if let Some(expected) = condition.equals.as_deref().or(condition.label.as_deref()) {
        parts.push(format!("text == {expected:?}"));
    }
    if let Some(needle) = condition
        .contains
        .as_deref()
        .or(condition.label_contains.as_deref())
    {
        parts.push(format!("text contains {needle:?}"));
    }
    if let Some(expected) = condition.value.as_deref() {
        parts.push(format!("value == {expected:?}"));
    }
    if let Some(status) = condition.status.as_ref() {
        let pairs: Vec<String> = status.iter().map(|(k, v)| format!("{k}={v}")).collect();
        parts.push(format!("status {{{}}}", pairs.join(", ")));
    }
    if let Some(expected) = condition.count {
        parts.push(format!("count == {expected}"));
    }
    if let Some(expected) = condition.min_count {
        parts.push(format!("count >= {expected}"));
    }
    if parts.is_empty() {
        "the element to exist".to_owned()
    } else {
        parts.join(" and ")
    }
}

#[cfg(test)]
fn describe_expectation(
    equals: Option<&str>,
    contains: Option<&str>,
    count: Option<usize>,
    min_count: Option<usize>,
) -> String {
    describe_condition(&Condition {
        id: String::new(),
        equals: equals.map(str::to_owned),
        contains: contains.map(str::to_owned),
        count,
        min_count,
        ..Condition::default()
    })
}

fn describe_tap(id: Option<&str>, text: Option<&str>, within: Option<&str>) -> String {
    let target = match (id, text) {
        (Some(id), _) => format!("`{id}`"),
        (None, Some(text)) => format!("a control labelled {text:?}"),
        (None, None) => "a control".to_owned(),
    };
    match within {
        Some(within) => format!("{target} inside `{within}`"),
        None => target,
    }
}

/// Evaluates a read-only DOM query, retrying transient `EVAL_ATTEMPT_TIMEOUT` stalls up to
/// `EVAL_TIMEOUT`.
async fn eval<R: Runtime>(webview: &Webview<R>, script: String) -> Result<Value, String> {
    let deadline = Instant::now() + EVAL_TIMEOUT;
    loop {
        match eval_once(webview, script.clone(), EVAL_ATTEMPT_TIMEOUT).await? {
            Some(raw) => return parse_result(&raw),
            None if Instant::now() >= deadline => {
                return Err(format!(
                    "the webview never answered a query within {:?} (is the page loaded?)",
                    EVAL_TIMEOUT
                ));
            }
            None => tokio::time::sleep(POLL).await,
        }
    }
}

/// Evaluates a side-effecting UI script (`click`, `type`, harness reset) **once** with the full
/// `EVAL_TIMEOUT` budget. Never retries on timeout, because a stalled WebView may execute the
/// action right after an early timeout and retrying would fire a duplicate BLE command.
async fn eval_action<R: Runtime>(webview: &Webview<R>, script: String) -> Result<Value, String> {
    match eval_once(webview, script, EVAL_TIMEOUT).await? {
        Some(raw) => parse_result(&raw),
        None => Err(format!(
            "the webview never answered an action within {:?} (not retried to avoid duplicate clicks)",
            EVAL_TIMEOUT
        )),
    }
}

async fn eval_once<R: Runtime>(
    webview: &Webview<R>,
    script: String,
    attempt_timeout: Duration,
) -> Result<Option<String>, String> {
    let expr = script.trim().trim_end_matches(';');
    let wrapped = format!(
        "(() => {{ try {{ return ({expr}); }} catch (err) {{ return {{ __bleng_eval_error: String(err) }}; }} }})()"
    );
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<String>(1);
    webview
        .eval_with_callback(wrapped, move |raw| {
            let _ = sender.try_send(raw);
        })
        .map_err(|error| format!("the webview refused the query: {error}"))?;
    match tokio::time::timeout(attempt_timeout, receiver.recv()).await {
        Ok(value) => Ok(value),
        Err(_) => Ok(None),
    }
}

fn parse_result(raw: &str) -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("unreadable query result: {error}"))?;
    let parsed = match value {
        Value::String(inner) => serde_json::from_str(&inner)
            .map_err(|error| format!("unreadable query result: {error}"))?,
        other => other,
    };
    if let Some(error) = parsed.get("__bleng_eval_error").and_then(Value::as_str) {
        return Err(format!("webview script threw: {error}"));
    }
    Ok(parsed)
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value).expect("a string always serializes")
}

fn css_attr_selector(testid: &str) -> String {
    let escaped = testid.replace('\\', "\\\\").replace('"', "\\\"");
    format!("[data-testid=\"{escaped}\"]")
}

fn query_script(testid: &str) -> String {
    let selector = js_string(&css_attr_selector(testid));
    let mut script = String::from("(() => { const els = Array.from(document.querySelectorAll(");
    script.push_str(&selector);
    script.push_str(
        ")); const texts = els.map((el) => (el.textContent || '').trim()); \
         const first = els[0] || null; \
         return { found: els.length > 0, count: els.length, texts: texts, \
         text: texts.join('\\n'), enabled: first ? !Boolean(first.disabled) : false, \
         value: first && 'value' in first ? String(first.value ?? '') : null }; })()",
    );
    script
}

fn first_node_containing(value: &Value, needle: &str) -> Option<String> {
    value
        .get("texts")
        .and_then(Value::as_array)
        .and_then(|nodes| {
            nodes
                .iter()
                .filter_map(Value::as_str)
                .find(|text| text.contains(needle))
        })
        .map(str::to_owned)
}

fn type_script(
    testid: &str,
    text: &str,
    within: Option<&str>,
    within_text: Option<&str>,
) -> String {
    let mut script = String::from("(() => { ");
    push_scope(
        &mut script,
        within,
        within_text,
        "{ typed: false, reason: 'scope-missing' }",
    );
    script.push_str(" const el = scope.querySelector(");
    script.push_str(&js_string(&css_attr_selector(testid)));
    script.push_str(
        "); if (!el) return { typed: false, reason: 'missing' }; \
         if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)) \
           return { typed: false, reason: 'not-input' }; \
         if (el.disabled) return { typed: false, reason: 'disabled' }; \
         const prototype = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype \
           : HTMLInputElement.prototype; \
         const setter = Object.getOwnPropertyDescriptor(prototype, 'value').set; \
         setter.call(el, ",
    );
    script.push_str(&js_string(text));
    script.push_str(
        "); el.dispatchEvent(new Event('input', { bubbles: true })); \
         return { typed: true, value: el.value }; })()",
    );
    script
}

fn push_scope(script: &mut String, within: Option<&str>, within_text: Option<&str>, missing: &str) {
    script.push_str("const scopes = ");
    match within {
        Some(id) => {
            script.push_str("Array.from(document.querySelectorAll(");
            script.push_str(&js_string(&css_attr_selector(id)));
            script.push_str("))");
        }
        None => script.push_str("[document]"),
    }
    script.push_str("; const scope = ");
    script.push_str(&js_string(within_text.unwrap_or_default()));
    script
        .push_str(" === '' ? scopes[0] : scopes.find((node) => (node.textContent || '').includes(");
    script.push_str(&js_string(within_text.unwrap_or_default()));
    script.push_str(")); if (!scope) return ");
    script.push_str(missing);
    script.push(';');
}

fn tap_script(
    selector: Option<&str>,
    text: Option<&str>,
    within: Option<&str>,
    within_text: Option<&str>,
) -> String {
    let mut script = String::from("(() => { ");
    push_scope(
        &mut script,
        within,
        within_text,
        "{ clicked: false, reason: 'scope-missing' }",
    );
    script.push_str(" const label = (el) => (el.textContent || '').trim(); const wanted = ");
    script.push_str(&js_string(text.unwrap_or_default()));
    script.push_str("; const candidates = Array.from(scope.querySelectorAll(");
    script.push_str(&js_string(selector.unwrap_or("button")));
    script.push_str(
        ")); const target = wanted === '' ? candidates[0] \
         : candidates.find((el) => label(el) === wanted) \
           || candidates.find((el) => label(el).includes(wanted)); \
         if (!target) return { clicked: false, reason: 'not-found', candidates: candidates.map(label) }; \
         if (target.disabled) return { clicked: false, reason: 'disabled', text: label(target) }; \
         target.click(); return { clicked: true, text: label(target) }; })()",
    );
    script
}

fn elapsed_millis(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(limit).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
#[path = "scene_tests.rs"]
mod tests;
