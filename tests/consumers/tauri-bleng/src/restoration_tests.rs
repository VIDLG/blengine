use super::*;
use serde_json::{Value, json};

fn documents() -> PathBuf {
    let dir = std::env::temp_dir().join(crate::random_uuid_v4());
    fs::create_dir(&dir).unwrap();
    dir
}

fn arm(dir: &Path, id: &str, expires: u64) {
    let marker = json!({"run_id": id, "expires_unix_ms": expires});
    fs::write(dir.join(ARM), marker.to_string()).unwrap();
}

#[test]
fn boot_and_first_callback_share_identity_even_with_console_off() {
    for count in [0_u64, 2] {
        let dir = documents();
        let id = crate::random_uuid_v4();
        let expires = unix_ms().unwrap() + MAX_WINDOW_MS;
        arm(&dir, &id, expires);
        let subscriber = subscriber(Some(&dir), tracing_subscriber::EnvFilter::new("off"));
        assert!(!dir.join(ARM).exists());
        let boot_path = dir.join(format!("bleng-restoration-{id}-boot.json"));
        let callback = dir.join(format!("bleng-restoration-{id}-callback.json"));
        let mut boot: Value = serde_json::from_slice(&fs::read(&boot_path).unwrap()).unwrap();
        assert!(crate::is_canonical_uuid(boot["boot_id"].as_str().unwrap()));
        assert_eq!(
            boot,
            json!({"boot_id": boot["boot_id"], "pid": std::process::id(), "run_id": id, "retained_peer_count": 0})
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "other", retained_peer_count = 9_u64);
            tracing::info!(target: "bleng_backend_apple::will_restore_state", unrelated = 9_u64);
            assert!(!callback.exists());
            let retained_peer_count = count;
            tracing::info!(target: "bleng_backend_apple::will_restore_state", retained_peer_count, "centralManager:willRestoreState:");
            tracing::info!(target: "bleng_backend_apple::will_restore_state", retained_peer_count = 9_u64);
        });
        boot["retained_peer_count"] = json!(count);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&callback).unwrap()).unwrap(),
            boot
        );
        arm(&dir, &id, expires);
        assert!(Evidence::claim(&dir).is_none());
        fs::remove_file(callback).unwrap();
        arm(&dir, &id, expires);
        assert!(Evidence::claim(&dir).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn relaunch_only_consumes_the_interrupted_restoration_plan() {
    let dir = documents();
    let path = dir.join("plan.json");
    let id = crate::random_uuid_v4();
    retire_plan(&path, &id).unwrap();
    for (scene, run_id, consumed) in [
        ("scan", id.clone(), false),
        (
            "ios-pending-connect-restore",
            crate::random_uuid_v4(),
            false,
        ),
        ("ios-pending-connect-restore", id.clone(), true),
    ] {
        let body = json!({"scene": scene, "run_id": run_id}).to_string();
        fs::write(&path, &body).unwrap();
        retire_plan(&path, &id).unwrap();
        assert_eq!(path.exists(), !consumed);
        if !consumed {
            assert_eq!(fs::read_to_string(&path).unwrap(), body);
        }
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn invalid_or_stale_marker_is_consumed_without_evidence() {
    let dir = documents();
    let now = unix_ms().unwrap();
    let id = crate::random_uuid_v4();
    for (run, expires) in [
        ("../bad", now + 5000),
        (id.as_str(), now),
        (id.as_str(), now + 600_000),
    ] {
        arm(&dir, run, expires);
        assert!(Evidence::claim(&dir).is_none());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }
    fs::remove_dir(dir).unwrap();
}
