//! One-shot iOS test-host evidence. A system launch has no harness arguments or console.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tracing::{Event, Metadata, Subscriber, field};
use tracing_subscriber::{Layer, layer::Context};

const ARM: &str = "bleng-restoration-arm.json";
const MAX_WINDOW_MS: u64 = 300_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arm {
    run_id: String,
    expires_unix_ms: u64,
}

impl Arm {
    fn fresh(&self, now: u64) -> bool {
        (1..=MAX_WINDOW_MS).contains(&self.expires_unix_ms.saturating_sub(now))
    }
}

fn unix_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

struct Evidence {
    arm: Arm,
    boot_id: String,
    documents: PathBuf,
    callback: Once,
}

// The old process must keep its plan until the harness verifies the pending link.
// Consume it on relaunch before starting a watcher that could replay it.
fn retire_plan(path: &Path, id: &str) -> io::Result<()> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if let Ok(plan) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && plan["scene"] == "ios-pending-connect-restore"
        && plan["run_id"] == id
    {
        fs::remove_file(path)?;
    }
    Ok(())
}

impl Evidence {
    fn claim(documents: &Path) -> Option<Self> {
        let marker = documents.join(ARM);
        let metadata = marker.symlink_metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        let boot_id = super::random_uuid_v4();
        // Claim before parsing so a bad or interrupted attempt cannot arm another launch.
        let claimed = documents.join(format!(".bleng-restoration-{boot_id}.arm"));
        fs::rename(marker, &claimed).ok()?;
        let bytes = (metadata.len() <= 1024).then(|| fs::read(&claimed));
        fs::remove_file(claimed).ok()?;
        let arm: Arm = serde_json::from_slice(&bytes?.ok()?).ok()?;
        if !super::is_canonical_uuid(&arm.run_id) || !arm.fresh(unix_ms()?) {
            return None;
        }
        let evidence = Self {
            arm,
            boot_id,
            documents: documents.to_owned(),
            callback: Once::new(),
        };
        if evidence.path("callback").try_exists().ok()? {
            return None;
        }
        #[cfg(target_os = "ios")]
        retire_plan(
            &documents.join(super::contract::names().plan.clone()),
            &evidence.arm.run_id,
        )
        .ok()?;
        evidence.publish("boot", 0).ok()?;
        Some(evidence)
    }

    fn path(&self, phase: &str) -> PathBuf {
        self.documents.join(format!(
            "bleng-restoration-{}-{phase}.json",
            self.arm.run_id
        ))
    }

    fn publish(&self, phase: &str, retained_peer_count: u64) -> io::Result<()> {
        let data = serde_json::to_vec(&serde_json::json!({
            "run_id": self.arm.run_id,
            "boot_id": self.boot_id,
            "pid": std::process::id(),
            "retained_peer_count": retained_peer_count,
        }))?;
        let path = self.path(phase);
        let tmp = path.with_extension(format!("{}.tmp", self.boot_id));
        let mut file = fs::File::create_new(&tmp)?;
        // Publish the synced file atomically without replacing an earlier run's evidence.
        let result = file
            .write_all(&data)
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::hard_link(&tmp, path));
        let _ = fs::remove_file(tmp);
        result
    }
}

pub(super) fn subscriber(
    documents: Option<&Path>,
    filter: tracing_subscriber::EnvFilter,
) -> impl Subscriber + Send + Sync + 'static {
    use tracing_subscriber::layer::SubscriberExt as _;

    // Console verbosity must not suppress an armed restoration observation.
    let evidence = documents.and_then(Evidence::claim);
    tracing_subscriber::registry()
        .with(evidence.with_filter(tracing_subscriber::filter::filter_fn(matches)))
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(filter),
        )
}

fn matches(metadata: &Metadata<'_>) -> bool {
    metadata.is_event() && metadata.target() == "bleng_backend_apple::will_restore_state"
}

#[derive(Default)]
struct RetainedCount(Option<u64>);

impl field::Visit for RetainedCount {
    fn record_u64(&mut self, field: &field::Field, value: u64) {
        if field.name() == "retained_peer_count" {
            self.0 = Some(value);
        }
    }

    fn record_debug(&mut self, _: &field::Field, _: &dyn std::fmt::Debug) {}
}

impl<S: Subscriber> Layer<S> for Evidence {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut count = RetainedCount::default();
        event.record(&mut count);
        if let Some(count) = count.0
            && unix_ms().is_some_and(|now| self.arm.fresh(now))
        {
            self.callback.call_once(|| {
                let _ = self.publish("callback", count);
            });
        }
    }
}

#[cfg(test)]
#[path = "restoration_tests.rs"]
mod tests;
