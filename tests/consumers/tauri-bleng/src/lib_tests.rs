//! The two things this sample itself owns: the receipt its mobile lanes read, and — where the
//! feature is on — a **real** radio linked through the same provider seam the macOS host uses.
//!
//! The plugin pins the command surface, the owner names and the install path; this crate adds no
//! adapter logic, so what is left to prove here is the app-side receipt vocabulary and the build.

/// A fact repeated by two observers is one line, and every line lands whole (one `write_all` per
/// line with `O_APPEND`): the mobile lanes parse this file, so an interleaved line is lost evidence.
#[test]
fn the_receipt_records_each_distinct_fact_once() {
    let path = std::env::temp_dir().join(format!("bleng-receipt-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&path);
    super::receipt::set_path(path.clone());

    super::receipt::record("test=first");
    super::receipt::record("test=first");
    super::receipt::record("test=second");

    let text = std::fs::read_to_string(&path).expect("the receipt was written");
    assert_eq!(text, "bleng: test=first\nbleng: test=second\n");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn formal_identity_argument_parser_and_uuid_generator_match_contract() {
    let valid = "12345678-1234-4abc-8def-1234567890ab";
    assert_eq!(
        super::formal_identity_run_id(["app", "--bleng-test-run-id", valid]),
        Some(valid.to_owned())
    );
    assert_eq!(
        super::formal_identity_run_id(["app", &format!("--bleng-test-run-id={valid}")]),
        None
    );
    assert_eq!(
        super::formal_identity_run_id(["app", "--bleng-test-run-id", "not-a-uuid"]),
        None
    );
    let generated = super::random_uuid_v4();
    assert!(
        super::is_canonical_uuid(&generated),
        "generated boot_id {generated} must be a canonical lowercase UUID"
    );
}

#[test]
fn scene_claim_survives_restart_without_consuming_the_active_restoration_plan() {
    use std::fs;
    let dir = std::env::temp_dir().join(super::random_uuid_v4());
    fs::create_dir(&dir).unwrap();
    let names = super::contract::names();
    let plan = dir.join(&names.plan);
    let marker = dir.join(&names.scene_claim);
    let receipt = |id: &str| dir.join(format!("bleng-scene-receipt-{id}.json"));
    let claim = |id: &str| super::claim_scene(&plan, Some(id), &receipt(id));
    let active = br#"{"scene":"ios-pending-connect-restore","run_id":"abandoned"}"#;
    fs::write(&plan, active).unwrap();
    assert!(claim("abandoned").unwrap());
    assert_eq!(fs::read(&plan).unwrap(), active);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "abandoned");
    // A fresh process has only the plan and marker, with no receipt or seen set.
    assert!(!claim("abandoned").unwrap());
    fs::write(&plan, br#"{"run_id":"next"}"#).unwrap();
    super::remove_current_plan(&plan, "abandoned");
    assert!(plan.exists());
    assert!(claim("next").unwrap());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "next");
    fs::write(receipt("next"), br#"{"run_id":"next"}"#).unwrap();
    fs::write(&plan, br#"{"run_id":"successor"}"#).unwrap();
    super::remove_current_plan(&plan, "next");
    assert!(plan.exists());
    assert!(claim("successor").unwrap());
    assert!(!claim("next").unwrap());
    assert!(super::claim_scene(&plan, None, &receipt("next")).unwrap());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "successor");
    super::remove_current_plan(&plan, "successor");
    assert!(!plan.exists());
    fs::create_dir(marker.with_extension("txt.tmp")).unwrap();
    assert!(claim("blocked").is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "successor");
    fs::remove_dir_all(dir).unwrap();
}

/// The reuse claim, measured: this mobile sample builds a **real** radio through the same
/// `provider::backend(Apple)` the macOS host builds it with — not a second construction path.
/// macOS only, because that is where the host's own radio is; the real CoreBluetooth adapter is
/// the evidence (no peer is needed to observe it).
#[cfg(all(target_os = "macos", feature = "apple-backend"))]
#[test]
fn the_real_apple_backend_is_built_through_the_macos_provider_seam() {
    let backend = bleng::provider::backend(bleng::BackendChoice::Apple)
        .expect("the Apple backend is linked into this build");
    let (bleng, snapshot) = tauri::async_runtime::block_on(bleng::Bleng::open(
        backend,
        std::time::Duration::from_secs(10),
    ))
    .expect("assemble the real owner");
    assert_eq!(
        snapshot.state,
        bleng_core::AdapterState::PoweredOn,
        "the produced backend is a real adapter, not a test double"
    );
    let resources = tauri::async_runtime::block_on(bleng.shutdown()).expect("shutdown");
    assert_eq!(resources.get("callbacks"), Some(&0));
}
