//! In-process scene driver: run a host-owned plan against the window's pinned surface.
//!
//! A scene is a JSON plan of `wait` / `tap` / `read` / `sleep` steps — the same vocabulary
//! the mobile plans use (`tools/react_native/scene_plans.py`) — executed inside the real
//! Tauri window. The driver evaluates one small, fixed DOM query per poll and reads the
//! result back through `eval_with_callback`; plan data never becomes script, only
//! `data-testid` values, button labels and expected text do, and those are JSON-escaped.
//!
//! The App knows nothing about scenes. Its whole obligation is the pinned `data-testid`
//! surface (`phase`, `host-platform`, `adapter-name`, `advertisement`, `connection`,
//! `log-line`), which the browser lane asserts against too, so the two lanes cannot drift.
//!
//! One run writes one receipt: the plan, the backend, every step with its observation and
//! timing, the supervisor's resource snapshot and a single verdict. Exit code is 0 for
//! `passed`, 1 for `failed`, 2 for a plan that never ran.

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
///
/// `wry` drops the callback when the page never runs the script, but a page that is loaded and
/// then stops responding leaves the callback registered and never called. Without this bound the
/// whole plan would wait forever on a surface that will not answer, which is a failure a receipt
/// must report rather than hang on.
const EVAL_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(2_000);
const DEFAULT_STEP_TIMEOUT_MS: u64 = 10_000;
/// The launch must name the fixture's coordination directory for a `handoff` step to act.
const HANDOFF_ENV: &str = "BLENG_SCENE_COORDINATION";
/// Where a launch without that variable hands off instead: a directory beside the scene receipt, so
/// a host that can only read the app's container can still serve the request.
const HANDOFF_DIR_NAME: &str = "handoff";
/// How long an acknowledged handoff may take. The host is a person's machine driving a radio, so
/// this bounds a lost request rather than a slow one.
const HANDOFF_ACK_TIMEOUT: Duration = Duration::from_secs(30);
/// The closed action vocabulary, embedded at compile time from the file the plan validator
/// (`tools/scenes/plan_schema.py`) reads too, so a marker this driver executes cannot be one the
/// validator rejects — the drift that once failed `peer-withdraw` before a single step ran.
///
/// Each name is a marker the fixture's coordination routine waits on, and `acked` says whether the
/// fixture acknowledges it by writing `<action>-applied`. A gate the fixture only consumes
/// (`subscription-enabled`) needs no ack. A fact the plan must observe before its next step
/// (`peer-withdraw` — the peer is really gone) does: without the ack the plan would race the radio
/// and could "prove" a standing link that had a peer all along.
const HANDOFF_VOCABULARY: &str = include_str!("../../../../tools/scenes/handoffs.json");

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
            .expect("tools/scenes/handoffs.json is a handoff vocabulary")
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

fn default_step_timeout_ms() -> u64 {
    DEFAULT_STEP_TIMEOUT_MS
}

/// One scene plan.
#[derive(Debug, Deserialize)]
pub struct Plan {
    /// Scene identity, written into the receipt.
    pub scene: String,
    /// Default budget for one step.
    #[serde(default = "default_step_timeout_ms")]
    pub step_timeout_ms: u64,
    pub steps: Vec<Step>,
}

/// One step. The vocabulary is deliberately small: everything a scene needs is
/// "wait for the surface to say X", "press the control labelled Y" and "record Z".
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Step {
    /// Poll the surface until it matches, then continue. Without `timeout_ms` this is an
    /// immediate assertion (a `wait` that must already hold).
    Wait {
        /// `data-testid` to read.
        #[serde(default)]
        id: Option<String>,
        /// Exact text of the joined surface (trimmed).
        #[serde(default)]
        equals: Option<String>,
        /// Substring of the joined surface.
        #[serde(default)]
        contains: Option<String>,
        /// Exact number of matching nodes.
        #[serde(default)]
        count: Option<usize>,
        /// Minimum number of matching nodes — "at least one" against a real radio, where
        /// the exact count is not a fact the environment can promise.
        #[serde(default)]
        min_count: Option<usize>,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    /// Click the first enabled control that matches, optionally scoped to a `data-testid`
    /// (and, with `within_text`, to the first one whose text contains it).
    Tap {
        /// `data-testid` of the element to click (the first match).
        #[serde(default)]
        id: Option<String>,
        /// Button label to match (exact first, then substring).
        #[serde(default)]
        text: Option<String>,
        /// `data-testid` of the container to search inside.
        #[serde(default)]
        within: Option<String>,
        /// Substring that the scoped container's text must contain.
        #[serde(default)]
        within_text: Option<String>,
    },
    /// Set an input's value the way a person would, so React sees the change. `within` /
    /// `within_text` scope the lookup like `tap`, so a plan can address one row of a repeated
    /// control (every characteristic's write input shares one `data-testid`).
    Type {
        id: String,
        text: String,
        /// `data-testid` of the container to search inside.
        #[serde(default)]
        within: Option<String>,
        /// Substring that the scoped container's text must contain.
        #[serde(default)]
        within_text: Option<String>,
    },
    /// Record the surface's text under `as`. With `contains`, the first matching node's
    /// text is recorded instead of the joined text. `optional` records null when the
    /// surface is absent (a platform fact, not a scene failure).
    Read {
        id: String,
        #[serde(default)]
        contains: Option<String>,
        #[serde(default)]
        optional: bool,
        #[serde(rename = "as")]
        label: String,
    },
    Sleep {
        ms: u64,
    },
    /// A host action a device lane owns: the plan states *when*, the launch supplies *where*.
    ///
    /// The desktop lane's window is also its host, so a coordinate marker can be written here;
    /// the action vocabulary is closed (`subscription-enabled` / `subscription-disabled`) and the
    /// directory comes from `BLENG_SCENE_COORDINATION`, so a plan can never name a file to write.
    Handoff {
        action: String,
    },
}

impl Step {
    fn name(&self) -> &'static str {
        match self {
            Self::Wait { .. } => "wait",
            Self::Tap { .. } => "tap",
            Self::Type { .. } => "type",
            Self::Read { .. } => "read",
            Self::Sleep { .. } => "sleep",
            Self::Handoff { .. } => "handoff",
        }
    }
}

#[derive(Debug, Serialize)]
struct StepRecord {
    index: usize,
    op: &'static str,
    ok: bool,
    elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// Reads and validates one plan file.
pub fn read_plan(path: &Path) -> Result<Plan, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read the plan {}: {error}", path.display()))?;
    parse_plan(&text).map_err(|detail| format!("{}: {detail}", path.display()))
}

/// Parses and validates one plan. Validation is structural: a `wait` without an `id`, or a
/// `tap` with neither `id` nor `text`, is a plan error rather than a step that silently
/// matches everything.
pub fn parse_plan(text: &str) -> Result<Plan, String> {
    let plan: Plan =
        serde_json::from_str(text).map_err(|error| format!("cannot parse the plan: {error}"))?;
    for (index, step) in plan.steps.iter().enumerate() {
        match step {
            Step::Wait { id: None, .. } => {
                return Err(format!("step {index}: `wait` needs an `id`"));
            }
            Step::Tap {
                id: None,
                text: None,
                ..
            } => {
                return Err(format!("step {index}: `tap` needs an `id` or a `text`"));
            }
            Step::Handoff { action } if action.trim().is_empty() => {
                return Err(format!("step {index}: `handoff` needs its `action`"));
            }
            Step::Handoff { action } if handoff(action).is_none() => {
                return Err(format!(
                    "step {index}: `handoff` action {action:?} is not in the vocabulary"
                ));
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
            let handoff_dir = receipt_path
                .parent()
                .map(|parent| parent.join(HANDOFF_DIR_NAME));
            for (index, step) in plan.steps.iter().enumerate() {
                let began = Instant::now();
                match run_step(&webview, step, plan.step_timeout_ms, handoff_dir.as_deref()).await {
                    Ok(outcome) => {
                        if let Some((label, value)) = outcome.record {
                            observations.insert(label, value);
                        }
                        records.push(StepRecord {
                            index,
                            op: step.name(),
                            ok: true,
                            elapsed_ms: elapsed_millis(began),
                            observed: outcome.observed,
                            detail: None,
                        });
                    }
                    Err(step_failure) => {
                        let detail = truncate(&step_failure.detail, 600);
                        records.push(StepRecord {
                            index,
                            op: step.name(),
                            ok: false,
                            elapsed_ms: elapsed_millis(began),
                            observed: step_failure.observed,
                            detail: Some(detail.clone()),
                        });
                        failure = Some(detail);
                        break;
                    }
                }
            }
        }
        Err(detail) => failure = Some(detail),
    }

    // Releasing the owner is part of the scene, not an exit detail: the receipt carries
    // the snapshot that proves the platform's native resources reached zero.
    let resources = match tauri_plugin_bleng::shutdown(app).await {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            if failure.is_none() {
                failure = Some(format!("the owner did not retire cleanly: {error}"));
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
        "scene": plan.scene,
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
    std::fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

async fn wait_for_webview<R: Runtime>(app: &AppHandle<R>) -> Result<Webview<R>, String> {
    let deadline = Instant::now() + WEBVIEW_WAIT;
    loop {
        // `get_webview` is behind Tauri's `unstable` feature; the window handle reaches the
        // same webview through `AsRef`.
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

/// A failed step: why, and (when the step read something) the surface it read, so the
/// receipt carries the machine-readable state instead of a wall of text in a message.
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

async fn run_step<R: Runtime>(
    webview: &Webview<R>,
    step: &Step,
    default_timeout_ms: u64,
    handoff_dir: Option<&Path>,
) -> Result<Outcome, StepFailure> {
    match step {
        Step::Wait {
            id,
            equals,
            contains,
            count,
            min_count,
            timeout_ms,
        } => {
            let id = id.as_deref().ok_or("`wait` needs an `id`")?;
            let budget = Duration::from_millis(timeout_ms.unwrap_or(0));
            let deadline = Instant::now() + budget;
            let mut last = eval(webview, query_script(id)).await?;
            loop {
                if surface_matches(
                    &last,
                    equals.as_deref(),
                    contains.as_deref(),
                    *count,
                    *min_count,
                ) {
                    return Ok(Outcome {
                        observed: Some(last),
                        record: None,
                    });
                }
                if Instant::now() >= deadline {
                    return Err(StepFailure::with_observed(
                        format!(
                            "`{}` did not match within {} ms: expected {}; last read {}",
                            id,
                            budget.as_millis(),
                            describe_expectation(
                                equals.as_deref(),
                                contains.as_deref(),
                                *count,
                                *min_count
                            ),
                            truncate(&last.to_string(), 400)
                        ),
                        last,
                    ));
                }
                tokio::time::sleep(POLL).await;
                last = eval(webview, query_script(id)).await?;
            }
        }
        Step::Tap {
            id,
            text,
            within,
            within_text,
        } => {
            let selector = id.as_deref().map(|id| format!("[data-testid=\"{id}\"]"));
            let script = tap_script(
                selector.as_deref(),
                text.as_deref(),
                within.as_deref(),
                within_text.as_deref(),
            );
            let value = eval(webview, script).await?;
            if value.get("clicked").and_then(Value::as_bool) != Some(true) {
                return Err(StepFailure::with_observed(
                    format!(
                        "`tap` {} did not click anything: {}",
                        describe_tap(id.as_deref(), text.as_deref(), within.as_deref()),
                        truncate(&value.to_string(), 400)
                    ),
                    value,
                ));
            }
            Ok(Outcome {
                observed: Some(value),
                record: None,
            })
        }
        Step::Type {
            id,
            text,
            within,
            within_text,
        } => {
            let script = type_script(id, text, within.as_deref(), within_text.as_deref());
            let value = eval(webview, script).await?;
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
        Step::Read {
            id,
            contains,
            optional,
            label,
        } => {
            let value = eval(webview, query_script(id)).await?;
            if value.get("found").and_then(Value::as_bool) != Some(true) {
                if *optional {
                    return Ok(Outcome {
                        observed: Some(value),
                        record: Some((label.clone(), Value::Null)),
                    });
                }
                return Err(StepFailure::with_observed(
                    format!("`read` found no `{id}`"),
                    value,
                ));
            }
            let text = match contains.as_deref() {
                Some(needle) => first_node_containing(&value, needle).ok_or_else(|| {
                    StepFailure::with_observed(
                        format!("`read` found no `{id}` node containing {needle:?}"),
                        value.clone(),
                    )
                })?,
                None => value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            };
            Ok(Outcome {
                observed: Some(value),
                record: Some((label.clone(), Value::String(text))),
            })
        }
        Step::Sleep { ms } => {
            let _ = default_timeout_ms;
            tokio::time::sleep(Duration::from_millis(*ms)).await;
            Ok(Outcome {
                observed: None,
                record: None,
            })
        }
        Step::Handoff { action } => {
            let _ = default_timeout_ms;
            let Some(acked) = handoff(action) else {
                return Err(StepFailure::new(format!(
                    "unknown `handoff` action {action:?}"
                )));
            };
            // The fixture's own directory when the launch can name one (the desktop lane); otherwise
            // the sandbox beside the receipt, which a host that can only read the app's container
            // serves and acknowledges.
            let directory = match std::env::var_os(HANDOFF_ENV) {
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
            let path = directory.join(action);
            std::fs::write(&path, b"ready\n").map_err(|error| {
                StepFailure::new(format!("cannot write {}: {error}", path.display()))
            })?;
            if acked {
                // The plan may only continue once the host has actually done the thing, so its
                // next observation cannot read a state that the radio had not reached yet.
                let ack = directory.join(format!("{action}-applied"));
                let deadline = Instant::now() + HANDOFF_ACK_TIMEOUT;
                while !ack.is_file() {
                    if Instant::now() >= deadline {
                        return Err(StepFailure::new(format!(
                            "`handoff` {action} was never acknowledged ({} missing)",
                            ack.display()
                        )));
                    }
                    tokio::time::sleep(POLL).await;
                }
            }
            Ok(Outcome {
                observed: Some(json!({
                    "action": action,
                    "path": path.display().to_string(),
                    "acknowledged": acked,
                })),
                record: None,
            })
        }
    }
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

fn describe_expectation(
    equals: Option<&str>,
    contains: Option<&str>,
    count: Option<usize>,
    min_count: Option<usize>,
) -> String {
    let mut parts = Vec::new();
    if let Some(expected) = equals {
        parts.push(format!("text == {expected:?}"));
    }
    if let Some(needle) = contains {
        parts.push(format!("text contains {needle:?}"));
    }
    if let Some(expected) = count {
        parts.push(format!("count == {expected}"));
    }
    if let Some(expected) = min_count {
        parts.push(format!("count >= {expected}"));
    }
    if parts.is_empty() {
        "the element to exist".to_owned()
    } else {
        parts.join(" and ")
    }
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

async fn eval<R: Runtime>(webview: &Webview<R>, script: String) -> Result<Value, String> {
    // The scene starts as soon as the app is built, which can be before the page has loaded:
    // `wry` drops the callback when the script never runs. That means `not ready yet`, not a
    // failure, so keep asking until the page answers or the budget runs out.
    let deadline = Instant::now() + EVAL_TIMEOUT;
    loop {
        match eval_once(webview, script.clone()).await? {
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

/// One evaluation. `None` means the webview dropped the callback (no page yet, or it was
/// replaced mid-load).
async fn eval_once<R: Runtime>(
    webview: &Webview<R>,
    script: String,
) -> Result<Option<String>, String> {
    // `eval_with_callback` takes a `Fn`, so the sender cannot be moved out of it; a bounded
    // channel with `try_send` answers exactly once and ignores any later call.
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<String>(1);
    webview
        .eval_with_callback(script, move |raw| {
            let _ = sender.try_send(raw);
        })
        .map_err(|error| format!("the webview refused the query: {error}"))?;
    match tokio::time::timeout(EVAL_ATTEMPT_TIMEOUT, receiver.recv()).await {
        Ok(value) => Ok(value),
        // No answer in this attempt: treat it as "not ready yet" and let the caller retry until
        // its own budget runs out.
        Err(_) => Ok(None),
    }
}

/// `wry` hands the callback the JSON-serialized value of the script. A script that returns a
/// string therefore arrives quoted; unwrap one level so a plan never depends on that detail.
fn parse_result(raw: &str) -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("unreadable query result: {error}"))?;
    match value {
        Value::String(inner) => serde_json::from_str(&inner)
            .map_err(|error| format!("unreadable query result: {error}")),
        other => Ok(other),
    }
}

/// A JSON string is a valid JavaScript string literal.
fn js_string(value: &str) -> String {
    serde_json::to_string(value).expect("a string always serializes")
}

fn query_script(testid: &str) -> String {
    let selector = js_string(&format!("[data-testid=\"{testid}\"]"));
    let mut script = String::from("(() => { const els = Array.from(document.querySelectorAll(");
    script.push_str(&selector);
    script.push_str(
        ")); const texts = els.map((el) => (el.textContent || '').trim()); \
         return { found: els.length > 0, count: els.length, texts: texts, \
         text: texts.join('\\n') }; })()",
    );
    script
}

/// The first node text that contains `needle`, from a `query_script` result.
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
    script.push_str(&js_string(&format!("[data-testid=\"{testid}\"]")));
    script.push_str(
        "); if (!el) return { typed: false, reason: 'missing' }; \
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

/// Emits `const scopes`/`const scope`, shared by `tap` and `type`: the first control with
/// `[data-testid=<within>]` whose text contains `within_text`, else the document. `missing`
/// is the JSON the generated script returns when no scope matched.
fn push_scope(script: &mut String, within: Option<&str>, within_text: Option<&str>, missing: &str) {
    script.push_str("const scopes = ");
    match within {
        Some(id) => {
            script.push_str("Array.from(document.querySelectorAll(");
            script.push_str(&js_string(&format!("[data-testid=\"{id}\"]")));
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

/// Keeps a failure message readable while the receipt keeps the whole observation.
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
