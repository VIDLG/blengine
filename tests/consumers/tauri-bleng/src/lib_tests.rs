//! The deferred-owner contract, driven through the function a platform bootstrap calls.
//!
//! `tauri::test::MockRuntime` runs the real plugin setup hook and the real [`install_owner`]; what
//! it cannot run is the platform (a `CBCentralManager`, a `BluetoothManager`) and therefore any
//! radio. The backend here is the dev fake: it proves the assembly path, not RF.

use std::sync::Arc;

use blehub_testkit::environment::FakeBackend;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

type TestApp = tauri::App<MockRuntime>;

/// A host that has not been given an owner yet, exactly as an app starts on a phone.
fn deferred() -> TestApp {
    mock_builder()
        .plugin(tauri_plugin_bleng::init_deferred())
        .build(mock_context(noop_assets()))
        .expect("the deferred plugin installs an empty state")
}

fn install(app: &TestApp) -> Result<(), String> {
    super::install_owner(&app.handle().clone(), Arc::new(FakeBackend::new()), "fake")
        .map_err(|error| error.to_string())
}

fn shutdown(app: &TestApp) -> std::collections::BTreeMap<String, u64> {
    tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(&app.handle().clone()))
        .expect("the owner retires")
}

#[test]
fn the_deferred_owner_accepts_the_backend_the_platform_built() {
    let app = deferred();
    install(&app).expect("the first delivery is accepted");
    // `shutdown` is the observable proof that an owner exists: with none, it reports nothing.
    let retired = shutdown(&app);
    assert_eq!(
        retired.get("callbacks"),
        Some(&0),
        "the owner retires through the same resource-zero contract as the macOS host: {retired:?}"
    );
}

#[test]
fn a_second_delivery_is_refused_instead_of_replacing_the_owner() {
    let app = deferred();
    install(&app).expect("the first delivery is accepted");
    let refusal = install(&app).expect_err("one owner per app");
    assert!(
        refusal.starts_with("lifecycle/owner_active:"),
        "the refusal names the reason a platform callback can log: {refusal}"
    );
    // The first owner is still the live one, so it still retires.
    assert_eq!(shutdown(&app).get("callbacks"), Some(&0));
}

#[test]
fn a_delivery_after_shutdown_is_refused_instead_of_resurrecting_the_owner() {
    let app = deferred();
    // No owner was ever delivered: shutdown has nothing to release, but it does close the state.
    let nothing = shutdown(&app);
    assert!(nothing.is_empty(), "nothing to retire: {nothing:?}");
    let refusal = install(&app).expect_err("a closed app cannot gain an owner");
    assert!(
        refusal.starts_with("lifecycle/bleng.closed:"),
        "the refusal names the reason a platform callback can log: {refusal}"
    );
}

/// The reuse claim, measured: this mobile sample builds a **real** radio through the same
/// `provider::backend(Apple)` the macOS host builds it with — not a second construction path.
/// macOS only, because that is the one target the Swift launcher links for today; the real
/// CoreBluetooth adapter is the evidence (no peer is needed to observe it).
#[cfg(all(target_os = "macos", feature = "apple-backend"))]
#[test]
fn the_real_apple_backend_is_built_through_the_macos_provider_seam() {
    let backend = bleng_host::provider::backend(bleng_host::provider::BackendChoice::Apple)
        .expect("the Apple backend is linked into this build");
    let mut host =
        tauri::async_runtime::block_on(bleng_host::Host::assemble_with(backend, "apple"))
            .expect("assemble the real owner");
    assert_eq!(
        host.adapter_snapshot().state,
        blehub::AdapterState::PoweredOn,
        "the produced backend is a real adapter, not a test double"
    );
    let resources = tauri::async_runtime::block_on(host.shutdown()).expect("shutdown");
    assert_eq!(resources.get("callbacks"), Some(&0));
}
