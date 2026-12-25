//! The Java seam: one context, one backend, and the framework calls the Rust core asks for.
//!
//! All JNI calls run outside the `Shared<State>` mutex so Android's Binder threads can never
//! deadlock re-entering state.
//!
//! JNI hygiene, implemented once here:
//!
//! * every call into Java goes through [`with_context`], which attaches a Rust-owned thread (the
//!   watchdog, a Tokio worker) **permanently** — attaching and detaching around every call is
//!   costly and frees nothing a local frame does not — and runs the call inside its own local
//!   reference frame, so a permanently attached thread or a long Binder callback does not
//!   accumulate local references;
//! * no error path leaves a Java exception pending for the next JNI call: [`failure`] takes it
//!   whatever the `jni` error was, and [`with_context`] sweeps once more before returning;
//! * every `extern "system"` entry runs its body under [`entry`], which catches a panic (unwinding
//!   into the JVM aborts the process) and never returns to Java with an exception pending. A
//!   dropped callback fails closed through the link watchdog, which retires whatever it left
//!   waiting.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, OnceLock, PoisonError, Weak};

thread_local! {
    // Android emutls lacks native `#[thread_local]`, triggering Clippy's lint on `const { ... }`.
    #[allow(clippy::missing_const_for_thread_local)]
    static GATT_CALLBACK_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn in_gatt_callback_thread() -> bool {
    GATT_CALLBACK_DEPTH.with(|depth| depth.get() > 0)
}

struct GattCallbackThreadGuard;

impl GattCallbackThreadGuard {
    fn enter() -> Self {
        GATT_CALLBACK_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for GattCallbackThreadGuard {
    fn drop(&mut self) {
        GATT_CALLBACK_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

use bleng_core::{
    AdapterSnapshot, BackendError, BleErrorCategory, BleEvent, BleEventError, BondState,
};
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue, JValueOwned};
use jni::sys::{jboolean, jint, jlong};
use jni::{JNIEnv, JavaVM};

use crate::io::{IoDispatch, IoNativeCall, NativeAction, NotificationTicket};
use crate::link::ClientId;
use crate::mapper;
use crate::model::{ScanObservation, Shared, scan_event};
use crate::scan::on_scan_failed;
use crate::topology::DescriptorTarget;

/// Local references one framework call may hold at once; a hint, the frame grows if needed.
const LOCAL_FRAME_CAPACITY: i32 = 16;

/// One failure crossing the seam, classified the way the canonical contract needs it.
#[derive(Debug)]
pub(crate) enum BridgeError {
    /// The app's `Context` was never installed (the seam was not initialized).
    Missing(String),
    /// The Android framework threw `java.lang.SecurityException` (missing/revoked runtime permission).
    Permission(String),
    /// The framework or the seam failed for another reason.
    Failed(String),
}

impl BridgeError {
    pub(crate) fn into_event_error(self) -> BleEventError {
        let (category, message) = match self {
            Self::Missing(message) => (BleErrorCategory::InvalidState, message),
            Self::Permission(message) => (BleErrorCategory::Permission, message),
            Self::Failed(message) => (BleErrorCategory::Backend, message),
        };
        bleng_backend_kit::event_error(category, message)
    }

    pub(crate) fn into_backend_error(self) -> BackendError {
        let detail = match self {
            Self::Missing(message) | Self::Permission(message) | Self::Failed(message) => message,
        };
        BackendError::BackendAssembly { detail }
    }
}

impl From<jni::errors::Error> for BridgeError {
    /// Only reached for the local frame itself; every call inside it classifies its own error.
    fn from(error: jni::errors::Error) -> Self {
        Self::Failed(format!("JNI local frame: {error}"))
    }
}

/// Classifies one failed JNI call, taking any exception it left pending.
///
/// A pending exception is taken regardless of which `jni` error came back: a failed allocation or
/// a wrong-type return can leave one behind too, and the next JNI call with an exception pending
/// is undefined behaviour (an abort under CheckJNI).
fn failure(env: &mut JNIEnv<'_>, operation: &str, error: jni::errors::Error) -> BridgeError {
    match take_exception(env) {
        Some((true, detail)) => BridgeError::Permission(format!("{operation}: {detail}")),
        Some((false, detail)) => BridgeError::Failed(format!("{operation}: {detail}")),
        None => BridgeError::Failed(format!("{operation}: {error}")),
    }
}

/// Describes, clears and renders the pending Java exception, if there is one.
/// Returns `(is_security_exception, message)`.
fn take_exception(env: &mut JNIEnv<'_>) -> Option<(bool, String)> {
    if !env.exception_check().unwrap_or(false) {
        return None;
    }
    let throwable = env.exception_occurred().ok();
    let _ = env.exception_describe();
    let _ = env.exception_clear();
    let Some(throwable) = throwable.filter(|value| !value.is_null()) else {
        return Some((false, "a Java exception (unreadable)".to_owned()));
    };
    let is_security = env
        .is_instance_of(&throwable, "java/lang/SecurityException")
        .unwrap_or(false);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    let text = match env.call_method(&throwable, "toString", "()Ljava/lang/String;", &[]) {
        Ok(value) => match value.l() {
            Ok(value) if !value.is_null() => {
                let value = JString::from(value);
                let text = env.get_string(&value).ok().map(String::from);
                let _ = env.delete_local_ref(value);
                text
            }
            _ => None,
        },
        Err(_) => None,
    };
    let _ = env.delete_local_ref(throwable);
    // `toString` itself may throw; that exception is not worth more than its absence.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    Some((
        is_security,
        text.unwrap_or_else(|| "a Java exception (no text)".to_owned()),
    ))
}

/// Clears an exception nobody classified, so it cannot reach the next JNI call or the caller.
fn sweep_exception(env: &mut JNIEnv<'_>, operation: &str) {
    if let Some((_, detail)) = take_exception(env) {
        tracing::warn!(
            target: "bleng_backend_android::seam",
            diagnostic = "exception_swept",
            operation,
            detail = %detail,
            "a Java exception was left pending and has been cleared"
        );
    }
}

struct Context {
    vm: JavaVM,
    class: GlobalRef,
    context: GlobalRef,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// The one live backend, so a Java callback can reach the state that registered it.
static BACKEND: OnceLock<Mutex<Option<Weak<Shared>>>> = OnceLock::new();

fn backend_slot() -> &'static Mutex<Option<Weak<Shared>>> {
    BACKEND.get_or_init(|| Mutex::new(None))
}

/// Registers the backend whose callbacks this process forwards.
pub(crate) fn register_backend(shared: Weak<Shared>) -> Result<(), ()> {
    let mut slot = backend_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if slot.as_ref().is_some_and(|weak| weak.strong_count() > 0) {
        return Err(());
    }
    *slot = Some(shared);
    Ok(())
}

/// Clears the global backend slot during `dispose` so a replacement backend can assemble
/// immediately without waiting for every `Arc<Shared>` clone to drop.
pub(crate) fn unregister_backend(shared: &std::sync::Arc<Shared>) {
    let mut slot = backend_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let matches = slot
        .as_ref()
        .and_then(Weak::upgrade)
        .is_some_and(|current| std::sync::Arc::ptr_eq(&current, shared));
    if matches {
        *slot = None;
    }
}

/// Captures the seam class and the app's `Context`. Idempotent per process.
pub fn install_context(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
    context: &JObject<'_>,
) -> Result<(), BackendError> {
    if context.is_null() {
        return Err(BackendError::InvalidConfiguration {
            field: "context".to_owned(),
            detail: "Android Context must not be null".to_owned(),
        });
    }
    let vm = env
        .get_java_vm()
        .map_err(|error| BridgeError::Failed(format!("cannot take the Java VM: {error}")))
        .map_err(BridgeError::into_backend_error)?;
    let class: &JObject<'_> = class;
    let class = env
        .new_global_ref(class)
        .map_err(|error| BridgeError::Failed(format!("cannot retain the seam class: {error}")))
        .map_err(BridgeError::into_backend_error)?;
    // Normalize to the process-scoped application Context so passing an Activity never leaks it.
    let app_context = env
        .call_method(
            context,
            "getApplicationContext",
            "()Landroid/content/Context;",
            &[],
        )
        .and_then(|value| value.l())
        .ok()
        .filter(|obj| !obj.is_null());
    let _ = env.exception_clear();
    let target = app_context.as_ref().unwrap_or(context);
    let context = env
        .new_global_ref(target)
        .map_err(|error| BridgeError::Failed(format!("cannot retain the app context: {error}")))
        .map_err(BridgeError::into_backend_error)?;
    if let Some(local) = app_context {
        let _ = env.delete_local_ref(local);
    }
    let _ = CONTEXT.set(Context { vm, class, context });
    Ok(())
}

fn with_context<T>(
    operation: &str,
    action: impl FnOnce(&mut JNIEnv<'_>, &JClass<'_>, &JObject<'_>) -> Result<T, BridgeError>,
) -> Result<T, BridgeError> {
    let Some(context) = CONTEXT.get() else {
        return Err(BridgeError::Missing(
            "the Android seam is not initialized (Java BlengSeam.initialize was never called)"
                .to_owned(),
        ));
    };
    let mut env = context
        .vm
        .attach_current_thread_permanently()
        .map_err(|error| {
            BridgeError::Failed(format!("{operation}: cannot attach to the JVM: {error}"))
        })?;
    let seam: &JClass<'_> = <&JClass>::from(&*context.class);
    let result = env.with_local_frame(LOCAL_FRAME_CAPACITY, |env| {
        let result = action(env, seam, &context.context);
        sweep_exception(env, operation);
        result
    });
    // A frame that could not be pushed leaves its `OutOfMemoryError` pending.
    sweep_exception(&mut env, operation);
    result
}

/// Executes queued native actions *after* releasing the state lock.
pub(crate) fn execute_actions(shared: &Shared, actions: &[NativeAction]) {
    for action in actions {
        match action {
            NativeAction::ReleaseClient(client) => release_client(*client),
            NativeAction::DisconnectGatt(client) => disconnect_gatt(shared, *client),
            NativeAction::ClearNotification(ticket) => {
                if let Some(connection) =
                    clear_notification(shared, *ticket, set_characteristic_notification)
                {
                    drive_io_loop(shared, connection);
                }
            }
            NativeAction::UnwatchBonds => {
                if let Err(error) = sync_bond_watch(shared) {
                    tracing::warn!(
                        target: "bleng_backend_android::bond",
                        detail = ?error,
                        "cannot reconcile the bond-state receiver"
                    );
                }
            }
            NativeAction::ClearPendingPin { address, token } => {
                clear_pending_pin(address, *token);
            }
            NativeAction::StopScan(client) => {
                let _ = stop_scan(*client);
            }
            NativeAction::DriveIo(connection) => drive_io_loop(shared, *connection),
        }
    }
}

fn clear_notification(
    shared: &Shared,
    ticket: NotificationTicket,
    set: impl FnOnce(ClientId, i32, bool) -> Result<(), BridgeError>,
) -> Option<u64> {
    if !shared.act(|state, _| ticket.claim_cleanup(state)) {
        return None;
    }
    let _ = set(ticket.client, ticket.instance, false);
    shared.act(|state, _| ticket.finish_cleanup(state))
}

/// Pumps one link's serialized GATT lane completely outside the state mutex.
pub(crate) fn drive_io_loop(shared: &Shared, connection: u64) {
    loop {
        if let Some((client, command)) = shared
            .act(|state, _| crate::link::take_pending_discovery_to_dispatch(state, connection))
        {
            if let Err(error) = discover_services(client) {
                let actions = shared.act(|state, events| {
                    crate::link::on_discovery_dispatch_failed(
                        state,
                        connection,
                        client,
                        command,
                        error.into_event_error(),
                        events,
                    )
                });
                if actions.is_empty() {
                    return;
                }
                continue;
            }
            return;
        }
        let next = shared.act(|state, _events| crate::io::take_next_to_dispatch(state, connection));
        let Some(dispatch) = next else {
            return;
        };
        let result = execute_io_dispatch(shared, &dispatch);
        if result.is_ok() && dispatch.notification.is_none() {
            return;
        }
        let cleanup = shared.act(|state, events| {
            if state.connection_for(dispatch.client) != Some(connection) {
                return None;
            }
            if let Err(error) = result {
                crate::io::on_dispatch_failed(
                    state,
                    connection,
                    dispatch.command,
                    error.into_event_error(),
                    events,
                );
            }
            dispatch
                .notification
                .and_then(|ticket| ticket.finish_submission(state))
        });
        if let Some(ticket) = cleanup {
            clear_notification(shared, ticket, set_characteristic_notification);
        }
        // A reentrant descriptor callback may have already tried to drive the fenced lane.
    }
}

fn execute_io_dispatch(shared: &Shared, dispatch: &IoDispatch) -> Result<(), BridgeError> {
    match &dispatch.call {
        IoNativeCall::Read { instance } => read_characteristic(dispatch.client, *instance),
        IoNativeCall::Write {
            instance,
            value,
            without_response,
        } => write_characteristic(dispatch.client, *instance, value, *without_response),
        IoNativeCall::ReadDescriptor { target } => read_descriptor(
            dispatch.client,
            target.characteristic_instance,
            target.descriptor_index,
        ),
        IoNativeCall::WriteDescriptor { target, value } => write_descriptor(
            dispatch.client,
            target.characteristic_instance,
            target.descriptor_index,
            value,
        ),
        IoNativeCall::Subscribe {
            target,
            enable,
            value,
        } => {
            if *enable {
                set_characteristic_notification(
                    dispatch.client,
                    target.characteristic_instance,
                    true,
                )?;
                if let Err(error) = write_descriptor(
                    dispatch.client,
                    target.characteristic_instance,
                    target.descriptor_index,
                    value,
                ) {
                    // Invalidation may already have requested the same rollback while JNI ran.
                    let ticket = dispatch.notification.expect("subscription holds a ticket");
                    shared.act(|state, _| ticket.rollback_enable(state));
                    return Err(error);
                }
                Ok(())
            } else {
                // Disable writes CCCD first; local registration is cleared only when the peer
                // acknowledges the write in `on_descriptor_write`.
                write_descriptor(
                    dispatch.client,
                    target.characteristic_instance,
                    target.descriptor_index,
                    value,
                )
            }
        }
        IoNativeCall::Rssi => read_rssi(dispatch.client),
        IoNativeCall::Mtu { request } => request_mtu(dispatch.client, *request),
        IoNativeCall::ReadPhy => read_phy(dispatch.client),
        IoNativeCall::SetPreferredPhy {
            tx_mask,
            rx_mask,
            phy_options,
        } => set_preferred_phy(dispatch.client, *tx_mask, *rx_mask, *phy_options),
    }
}

pub(crate) fn sdk_int() -> Result<i32, BridgeError> {
    with_context("Android API level", |env, _, _| {
        env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
            .and_then(|value| value.i())
            .map_err(|error| failure(env, "Build.VERSION.SDK_INT", error))
    })
}

pub(crate) fn adapter_snapshot() -> Result<AdapterSnapshot, BridgeError> {
    with_context("adapter snapshot", |env, class, context| {
        let value = env
            .call_static_method(
                class,
                "adapterSnapshot",
                "(Landroid/content/Context;)[B",
                &[JValue::Object(context)],
            )
            .and_then(|value| value.l())
            .map_err(|error| failure(env, "adapterSnapshot", error))?;
        let blob = byte_array(env, &value)?;
        mapper::adapter_snapshot(&blob).ok_or_else(|| {
            BridgeError::Failed("adapterSnapshot: the seam's snapshot was truncated".to_owned())
        })
    })
}

pub(crate) fn start_scan(
    client: ClientId,
    service_uuids: &[String],
    scan_mode: i32,
    phy: i32,
    report_delay_ms: u32,
    legacy: i32,
) -> Result<(), BridgeError> {
    with_context("start scan", |env, class, context| {
        let count = i32::try_from(service_uuids.len())
            .map_err(|_| BridgeError::Failed("startScan: too many service UUIDs".to_owned()))?;
        let array = env
            .new_object_array(count, "java/lang/String", JObject::null())
            .map_err(|error| failure(env, "scan filter", error))?;
        for (index, uuid) in service_uuids.iter().enumerate() {
            let index = i32::try_from(index)
                .map_err(|_| BridgeError::Failed("startScan: too many service UUIDs".to_owned()))?;
            let value = env
                .new_string(uuid)
                .map_err(|error| failure(env, "scan filter", error))?;
            let stored = env.set_object_array_element(&array, index, &value);
            // The array holds its own reference; this one would otherwise live until the frame pops.
            let _ = env.delete_local_ref(value);
            stored.map_err(|error| failure(env, "scan filter", error))?;
        }
        if let Err(error) = env.call_static_method(
            class,
            "startScan",
            "(Landroid/content/Context;J[Ljava/lang/String;IIJI)V",
            &[
                JValue::Object(context),
                JValue::Long(client.0),
                JValue::Object(&array),
                JValue::Int(scan_mode),
                JValue::Int(phy),
                JValue::Long(i64::from(report_delay_ms)),
                JValue::Int(legacy),
            ],
        ) {
            return Err(failure(env, "startScan", error));
        }
        Ok(())
    })
}

pub(crate) fn stop_scan(client: ClientId) -> Result<(), BridgeError> {
    with_context("stop scan", |env, class, _context| {
        if let Err(error) =
            env.call_static_method(class, "stopScan", "(J)V", &[JValue::Long(client.0)])
        {
            return Err(failure(env, "stopScan", error));
        }
        Ok(())
    })
}

pub(crate) fn connect_gatt(
    address: &str,
    client: ClientId,
    auto_connect: bool,
) -> Result<(), BridgeError> {
    with_context("connect", |env, class, context| {
        let address = env
            .new_string(address)
            .map_err(|error| failure(env, "connect address", error))?;
        let called = env.call_static_method(
            class,
            "connectGatt",
            "(Landroid/content/Context;Ljava/lang/String;JZ)Z",
            &[
                JValue::Object(context),
                JValue::Object(&address),
                JValue::Long(client.0),
                JValue::Bool(auto_connect.into()),
            ],
        );
        accept_bool(env, "connectGatt", "connect", called)
    })
}

pub(crate) fn close_all_gatts() {
    if let Err(error) = with_context("close all gatts", |env, class, _context| {
        env.call_static_method(class, "closeAllGatts", "()V", &[])
            .map_err(|error| failure(env, "closeAllGatts", error))?;
        Ok(())
    }) {
        tracing::warn!(?error, "cannot sweep remaining Android GATT clients");
    }
}

pub(crate) fn stop_any_scan() {
    if let Err(error) = with_context("stop any scan", |env, class, _context| {
        env.call_static_method(class, "stopAnyScan", "()V", &[])
            .map_err(|error| failure(env, "stopAnyScan", error))?;
        Ok(())
    }) {
        tracing::warn!(?error, "cannot sweep remaining Android scan callback");
    }
}

pub(crate) fn drain_gatt_callbacks() {
    if let Err(error) = with_context("drain gatt callbacks", |env, class, _context| {
        env.call_static_method(class, "drainGattCallbacks", "()V", &[])
            .map_err(|error| failure(env, "drainGattCallbacks", error))?;
        Ok(())
    }) {
        tracing::warn!(?error, "cannot drain Android GATT callback handler");
    }
}

pub(crate) fn release_client(client: ClientId) {
    if let Err(error) = close_gatt(client) {
        tracing::warn!(?error, ?client, "cannot release Android GATT client");
    }
}

fn close_gatt(client: ClientId) -> Result<(), BridgeError> {
    with_context("close", |env, class, _context| {
        env.call_static_method(class, "closeGatt", "(J)V", &[JValue::Long(client.0)])
            .map_err(|error| failure(env, "closeGatt", error))?;
        Ok(())
    })
}

fn disconnect_result(status: i32) -> Result<(), BleEventError> {
    let (category, message) = match status {
        0 => return Ok(()),
        1 => (
            BleErrorCategory::Permission,
            "Android denied GATT disconnect",
        ),
        2 => (
            BleErrorCategory::InvalidState,
            "Android GATT client is absent or invalid",
        ),
        _ => (
            BleErrorCategory::Backend,
            "unknown Android GATT disconnect result",
        ),
    };
    Err(bleng_backend_kit::event_error(category, message))
}

/// Both the original request and a reissue after a racing connect own the same terminal.
pub(crate) fn disconnect_gatt(shared: &Shared, client: ClientId) {
    let result = with_context("disconnect", |env, class, _context| {
        env.call_static_method(class, "disconnectGatt", "(J)I", &[JValue::Long(client.0)])
            .and_then(|value| value.i())
            .map_err(|error| failure(env, "disconnectGatt", error))
    })
    .map_err(BridgeError::into_event_error)
    .and_then(disconnect_result);
    if let Err(error) = result {
        let actions = shared.act(|state, events| {
            crate::link::on_disconnect_dispatch_failed(state, client, error, events)
        });
        execute_actions(shared, &actions);
    }
}

pub(crate) fn discover_services(client: ClientId) -> Result<(), BridgeError> {
    dispatch_bool(client, "discoverServices", "discovery")
}

pub(crate) fn read_characteristic(client: ClientId, instance: i32) -> Result<(), BridgeError> {
    with_context("read", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "readCharacteristic",
            "(JI)Z",
            &[JValue::Long(client.0), JValue::Int(instance)],
        );
        accept_bool(env, "readCharacteristic", "read", called)
    })
}

pub(crate) fn write_characteristic(
    client: ClientId,
    instance: i32,
    value: &[u8],
    without_response: bool,
) -> Result<(), BridgeError> {
    with_context("write", |env, class, _context| {
        let bytes = env
            .byte_array_from_slice(value)
            .map_err(|error| failure(env, "write value", error))?;
        let called = env.call_static_method(
            class,
            "writeCharacteristic",
            "(JI[BZ)Z",
            &[
                JValue::Long(client.0),
                JValue::Int(instance),
                JValue::Object(&bytes),
                JValue::Bool(without_response.into()),
            ],
        );
        accept_bool(env, "writeCharacteristic", "write", called)
    })
}

fn accept_bool<'local>(
    env: &mut JNIEnv<'local>,
    method: &str,
    operation: &str,
    called: Result<JValueOwned<'local>, jni::errors::Error>,
) -> Result<(), BridgeError> {
    let accepted = called
        .and_then(|value| value.z())
        .map_err(|error| failure(env, operation, error))?;
    if accepted {
        Ok(())
    } else {
        Err(BridgeError::Failed(format!(
            "{method}: the framework refused the request"
        )))
    }
}

fn dispatch_bool(client: ClientId, method: &str, operation: &str) -> Result<(), BridgeError> {
    with_context(operation, |env, class, _context| {
        let called = env.call_static_method(class, method, "(J)Z", &[JValue::Long(client.0)]);
        accept_bool(env, method, operation, called)
    })
}

pub(crate) fn read_rssi(client: ClientId) -> Result<(), BridgeError> {
    dispatch_bool(client, "readRssi", "read rssi")
}

pub(crate) fn request_mtu(client: ClientId, mtu: u16) -> Result<(), BridgeError> {
    with_context("request mtu", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "requestMtu",
            "(JI)Z",
            &[JValue::Long(client.0), JValue::Int(i32::from(mtu))],
        );
        accept_bool(env, "requestMtu", "request mtu", called)
    })
}

pub(crate) fn read_phy(client: ClientId) -> Result<(), BridgeError> {
    dispatch_bool(client, "readPhy", "read phy")
}

pub(crate) fn set_preferred_phy(
    client: ClientId,
    tx_mask: i32,
    rx_mask: i32,
    phy_options: i32,
) -> Result<(), BridgeError> {
    with_context("set preferred phy", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "setPreferredPhy",
            "(JIII)Z",
            &[
                JValue::Long(client.0),
                JValue::Int(tx_mask),
                JValue::Int(rx_mask),
                JValue::Int(phy_options),
            ],
        );
        accept_bool(env, "setPreferredPhy", "set preferred phy", called)
    })
}

fn set_characteristic_notification(
    client: ClientId,
    instance: i32,
    enable: bool,
) -> Result<(), BridgeError> {
    with_context("set notifications", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "setCharacteristicNotification",
            "(JIZ)Z",
            &[
                JValue::Long(client.0),
                JValue::Int(instance),
                JValue::Bool(enable.into()),
            ],
        );
        accept_bool(
            env,
            "setCharacteristicNotification",
            "set notifications",
            called,
        )
    })
}

pub(crate) fn read_descriptor(
    client: ClientId,
    instance: i32,
    descriptor: i32,
) -> Result<(), BridgeError> {
    dispatch_descriptor_bool(
        client,
        "readDescriptor",
        instance,
        descriptor,
        "read descriptor",
    )
}

pub(crate) fn write_descriptor(
    client: ClientId,
    instance: i32,
    descriptor: i32,
    value: &[u8],
) -> Result<(), BridgeError> {
    with_context("write descriptor", |env, class, _context| {
        let bytes = env
            .byte_array_from_slice(value)
            .map_err(|error| failure(env, "descriptor value", error))?;
        let called = env.call_static_method(
            class,
            "writeDescriptor",
            "(JII[B)Z",
            &[
                JValue::Long(client.0),
                JValue::Int(instance),
                JValue::Int(descriptor),
                JValue::Object(&bytes),
            ],
        );
        accept_bool(env, "writeDescriptor", "write descriptor", called)
    })
}

pub(crate) fn request_connection_priority(
    client: ClientId,
    priority: i32,
) -> Result<(), BridgeError> {
    with_context("connection priority", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "requestConnectionPriority",
            "(JI)Z",
            &[JValue::Long(client.0), JValue::Int(priority)],
        );
        accept_bool(
            env,
            "requestConnectionPriority",
            "connection priority",
            called,
        )
    })
}

pub(crate) fn refresh_gatt(client: ClientId) -> Result<(), BridgeError> {
    dispatch_bool(client, "refreshGatt", "refresh gatt")
}

// ---- system device table and bonding ----------------------------------------------------------

pub(crate) fn device_records() -> Result<Vec<mapper::DeviceEntry>, BridgeError> {
    with_context("device inventory", |env, class, context| {
        let value = env
            .call_static_method(
                class,
                "deviceRecords",
                "(Landroid/content/Context;)[B",
                &[JValue::Object(context)],
            )
            .and_then(|value| value.l())
            .map_err(|error| failure(env, "deviceRecords", error))?;
        let blob = byte_array(env, &value)?;
        mapper::device_records(&blob).ok_or_else(|| {
            BridgeError::Failed("deviceRecords: the seam's table was truncated".to_owned())
        })
    })
}

pub(crate) fn knows_address(address: &str) -> Result<bool, BridgeError> {
    with_context("address lookup", |env, class, context| {
        let value = env
            .new_string(address)
            .map_err(|error| failure(env, "device address", error))?;
        env.call_static_method(
            class,
            "knowsAddress",
            "(Landroid/content/Context;Ljava/lang/String;)Z",
            &[JValue::Object(context), JValue::Object(&value)],
        )
        .and_then(|value| value.z())
        .map_err(|error| failure(env, "knowsAddress", error))
    })
}

pub(crate) fn bond_state(address: &str) -> Result<Option<BondState>, BridgeError> {
    with_context("bond state", |env, class, context| {
        let value = env
            .new_string(address)
            .map_err(|error| failure(env, "device address", error))?;
        let state = env
            .call_static_method(
                class,
                "bondState",
                "(Landroid/content/Context;Ljava/lang/String;)I",
                &[JValue::Object(context), JValue::Object(&value)],
            )
            .and_then(|value| value.i())
            .map_err(|error| failure(env, "bondState", error))?;
        Ok(mapper::bond_state(state))
    })
}

pub(crate) fn create_bond(address: &str, token: i64, pin: Option<&str>) -> Result<(), BridgeError> {
    with_context("create bond", |env, class, context| {
        let addr = env
            .new_string(address)
            .map_err(|error| failure(env, "device address", error))?;
        let pin_obj = match pin {
            Some(pin) => {
                let bytes = env
                    .byte_array_from_slice(pin.as_bytes())
                    .map_err(|error| failure(env, "bond pin", error))?;
                JObject::from(bytes)
            }
            None => JObject::null(),
        };
        let called = env.call_static_method(
            class,
            "createBond",
            "(Landroid/content/Context;Ljava/lang/String;J[B)Z",
            &[
                JValue::Object(context),
                JValue::Object(&addr),
                JValue::Long(token),
                JValue::Object(&pin_obj),
            ],
        );
        accept_bool(env, "createBond", "create bond", called)
    })
}

pub(crate) fn remove_bond(address: &str, token: i64) -> Result<(), BridgeError> {
    with_context("remove bond", |env, class, context| {
        let value = env
            .new_string(address)
            .map_err(|error| failure(env, "device address", error))?;
        let called = env.call_static_method(
            class,
            "removeBond",
            "(Landroid/content/Context;Ljava/lang/String;J)Z",
            &[
                JValue::Object(context),
                JValue::Object(&value),
                JValue::Long(token),
            ],
        );
        accept_bool(env, "removeBond", "remove bond", called)
    })
}

pub(crate) fn clear_pending_pin(address: &str, token: i64) {
    let _ = with_context("clear pending pin", |env, class, _context| {
        let value = env
            .new_string(address)
            .map_err(|error| failure(env, "device address", error))?;
        env.call_static_method(
            class,
            "clearPendingPin",
            "(Ljava/lang/String;J)V",
            &[JValue::Object(&value), JValue::Long(token)],
        )
        .map_err(|error| failure(env, "clearPendingPin", error))?;
        Ok(())
    });
}

/// Whether this process's adapter-state receiver is registered, as last reconciled.
///
/// Mirrors [`BOND_WATCH`]: registration and unregistration serialize under one gate against
/// [`crate::backend::wants_adapter_watch`], so `initialize()` and `dispose()` can never interleave
/// their JNI calls and leak `adapterReceiver`.
static ADAPTER_WATCH: Mutex<bool> = Mutex::new(false);

/// Registers or releases the adapter-state receiver so it matches the process's live backend.
///
/// Reconciles against the currently registered [`BACKEND`] slot rather than the caller's handle
/// so a stale disposed backend thread can never unregister a replacement backend's receiver.
pub(crate) fn sync_adapter_watch(shared: &Shared) -> Result<(), BridgeError> {
    let mut watching = ADAPTER_WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let wanted = crate::backend::wants_adapter_watch(&shared.lock());
    match (wanted, *watching) {
        (true, false) => {
            watch_adapter()?;
            *watching = true;
        }
        (false, true) => {
            unwatch_adapter();
            *watching = false;
        }
        _ => {}
    }
    Ok(())
}

fn watch_adapter() -> Result<(), BridgeError> {
    with_context("watch adapter", |env, class, context| {
        let called = env.call_static_method(
            class,
            "watchAdapter",
            "(Landroid/content/Context;)Z",
            &[JValue::Object(context)],
        );
        accept_bool(env, "watchAdapter", "watch adapter", called)
    })
}

fn unwatch_adapter() {
    let _ = with_context("unwatch adapter", |env, class, context| {
        env.call_static_method(
            class,
            "unwatchAdapter",
            "(Landroid/content/Context;)V",
            &[JValue::Object(context)],
        )
        .map_err(|error| failure(env, "unwatchAdapter", error))?;
        Ok(())
    });
}

/// Whether this process's bond-state receiver is registered, as last reconciled.
///
/// The mutex is also the gate: the receiver's state follows the pending-bond set, read under the
/// state lock and applied under this lock, so two reconciliations cannot interleave their
/// framework calls and leave the receiver in the state the *older* read wanted.
static BOND_WATCH: Mutex<bool> = Mutex::new(false);

/// Registers or releases the bond-state receiver so it matches the process's live backend.
///
/// Level-triggered: callable from any thread (it never holds the state lock across JNI), any number
/// of times, and reconciles against the currently registered [`BACKEND`] slot so a stale disposed
/// backend thread can never unregister a replacement backend's receiver or wipe its pending PINs.
pub(crate) fn sync_bond_watch(shared: &Shared) -> Result<(), BridgeError> {
    let mut watching = BOND_WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    // A plain read: `act` could make this thread the event drainer while it holds the gate.
    let wanted = crate::bond::wants_bond_watch(&shared.lock());
    match (wanted, *watching) {
        (true, false) => {
            watch_bonds()?;
            *watching = true;
        }
        (false, true) => {
            unwatch_bonds();
            *watching = false;
        }
        _ => {}
    }
    Ok(())
}

fn watch_bonds() -> Result<(), BridgeError> {
    with_context("watch bonds", |env, class, context| {
        let called = env.call_static_method(
            class,
            "watchBonds",
            "(Landroid/content/Context;)Z",
            &[JValue::Object(context)],
        );
        accept_bool(env, "watchBonds", "watch bonds", called)
    })
}

fn unwatch_bonds() {
    let _ = with_context("unwatch bonds", |env, class, context| {
        env.call_static_method(
            class,
            "unwatchBonds",
            "(Landroid/content/Context;)V",
            &[JValue::Object(context)],
        )
        .map_err(|error| failure(env, "unwatchBonds", error))?;
        Ok(())
    });
}

fn dispatch_descriptor_bool(
    client: ClientId,
    method: &str,
    instance: i32,
    descriptor: i32,
    operation: &str,
) -> Result<(), BridgeError> {
    with_context(operation, |env, class, _context| {
        let called = env.call_static_method(
            class,
            method,
            "(JII)Z",
            &[
                JValue::Long(client.0),
                JValue::Int(instance),
                JValue::Int(descriptor),
            ],
        );
        accept_bool(env, method, operation, called)
    })
}

fn byte_array(env: &mut JNIEnv<'_>, value: &JObject<'_>) -> Result<Vec<u8>, BridgeError> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = <&JByteArray>::from(value);
    env.convert_byte_array(array)
        .map_err(|error| failure(env, "byte array", error))
}

/// A callback's byte array; empty when Java passed `null` or the copy failed.
fn callback_bytes(env: &mut JNIEnv<'_>, value: &JByteArray<'_>) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    match env.convert_byte_array(value) {
        Ok(bytes) => bytes,
        Err(_) => {
            sweep_exception(env, "callback byte array");
            Vec::new()
        }
    }
}

fn string_of(env: &mut JNIEnv<'_>, value: &JString<'_>) -> Result<String, ()> {
    if value.is_null() {
        return Err(());
    }
    match env.get_string(value) {
        Ok(text) => Ok(text.into()),
        Err(_) => {
            sweep_exception(env, "callback string");
            Err(())
        }
    }
}

/// Runs one `extern "system"` body: a panic is caught (unwinding into the JVM aborts the process)
/// and logged, and Java never gets control back with an exception pending.
///
/// Failing closed needs nothing more here: a dropped GATT callback leaves its operation armed
/// under the link watchdog, which retires it and the link; a dropped scan or presence fact is lost,
/// which is what the platform would have done had it never been delivered.
fn entry<'local>(
    name: &'static str,
    env: &mut JNIEnv<'local>,
    body: impl FnOnce(&mut JNIEnv<'local>),
) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| body(env))) {
        let detail = panic
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a non-text panic payload".to_owned());
        tracing::error!(
            target: "bleng_backend_android::seam",
            diagnostic = "callback_panicked",
            entry = name,
            detail = %detail,
            "a JNI entry panicked; its callback was dropped"
        );
    }
    sweep_exception(env, name);
}

// ---- JNI callbacks (Java -> Rust) -------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeScanResult(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    advertisement: JByteArray<'_>,
) {
    entry("nativeScanResult", &mut env, |env| {
        let blob = callback_bytes(env, &advertisement);
        if blob.is_empty() {
            return;
        }
        let Some(raw) = crate::mapper::advertisement(&blob) else {
            return;
        };
        forward(|state, events| {
            let observation = ScanObservation {
                identity: &raw.address,
                local_name: raw.local_name.as_deref(),
                service_uuids: &raw.service_uuids,
                manufacturer_data: &raw.manufacturer_data,
                service_data: &raw.service_data,
                rssi: raw.rssi,
                connectable: raw.connectable,
            };
            if let Some(event) = scan_event(state, ClientId(client), &observation) {
                events.push(event);
            }
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeScanFailed(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    error_code: jint,
) {
    entry("nativeScanFailed", &mut env, |_env| {
        forward(|state, events| on_scan_failed(state, ClientId(client), error_code, events));
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeConnectionState(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    status: jint,
    new_state: jint,
) {
    entry("nativeConnectionState", &mut env, |_env| {
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::link::on_connection_state(state, connection, status, new_state, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeServicesDiscovered(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    status: jint,
    topology: JByteArray<'_>,
    invalidated: jni::sys::jboolean,
) {
    entry("nativeServicesDiscovered", &mut env, |env| {
        let blob = callback_bytes(env, &topology);
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::link::on_services_discovered(
                state,
                connection,
                status,
                &blob,
                invalidated != 0,
                events,
            )
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeServiceChanged(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
) {
    entry("nativeServiceChanged", &mut env, |_env| {
        forward_gatt_actions(ClientId(client), crate::link::on_service_changed);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeCharacteristicRead(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    instance: jint,
    status: jint,
    value: JByteArray<'_>,
) {
    entry("nativeCharacteristicRead", &mut env, |env| {
        let value = callback_bytes(env, &value);
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_characteristic_read(state, connection, instance, status, value, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeCharacteristicWrite(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    instance: jint,
    status: jint,
) {
    entry("nativeCharacteristicWrite", &mut env, |_env| {
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_characteristic_write(state, connection, instance, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeRssi(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    rssi: jint,
    status: jint,
) {
    entry("nativeRssi", &mut env, |_env| {
        let rssi = rssi.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_rssi(state, connection, rssi, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeMtu(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    mtu: jint,
    status: jint,
) {
    entry("nativeMtu", &mut env, |_env| {
        let mtu = mtu.clamp(0, i32::from(u16::MAX)) as u16;
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_mtu(state, connection, mtu, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativePhyRead(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    tx_phy: jint,
    rx_phy: jint,
    status: jint,
) {
    entry("nativePhyRead", &mut env, |_env| {
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_phy_read(state, connection, tx_phy, rx_phy, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativePhyUpdate(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    tx_phy: jint,
    rx_phy: jint,
    status: jint,
) {
    entry("nativePhyUpdate", &mut env, |_env| {
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_phy_update(state, connection, tx_phy, rx_phy, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeDescriptorRead(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    instance: jint,
    descriptor: jint,
    status: jint,
    value: JByteArray<'_>,
) {
    entry("nativeDescriptorRead", &mut env, |env| {
        let value = callback_bytes(env, &value);
        let target = DescriptorTarget {
            characteristic_instance: instance,
            descriptor_index: descriptor,
        };
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_descriptor_read(state, connection, target, status, value, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeDescriptorWrite(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    instance: jint,
    descriptor: jint,
    status: jint,
) {
    entry("nativeDescriptorWrite", &mut env, |_env| {
        let target = DescriptorTarget {
            characteristic_instance: instance,
            descriptor_index: descriptor,
        };
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_descriptor_write(state, connection, target, status, events)
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeNotification(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    client: jlong,
    instance: jint,
    value: JByteArray<'_>,
) {
    entry("nativeNotification", &mut env, |env| {
        let value = callback_bytes(env, &value);
        forward_gatt_actions(ClientId(client), |state, connection, events| {
            crate::io::on_characteristic_changed(state, connection, instance, value, events);
            Vec::new()
        });
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeBondState(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    native_state: jint,
) {
    entry("nativeBondState", &mut env, |env| {
        let Ok(address) = string_of(env, &address) else {
            return;
        };
        let Some(shared) = shared() else {
            return;
        };
        let actions = shared.act(|state, events| {
            if state.disposed {
                return Vec::new();
            }
            crate::bond::on_bond_state(state, &address, native_state, events)
        });
        execute_actions(&shared, &actions);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeAdapterStateChanged(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    snapshot: JByteArray<'_>,
) {
    entry("nativeAdapterStateChanged", &mut env, |env| {
        let bytes = callback_bytes(env, &snapshot);
        let Some(snapshot) = mapper::adapter_snapshot(&bytes) else {
            return;
        };
        let Some(shared) = shared() else {
            return;
        };
        let actions = shared.act(|state, events| {
            if state.disposed {
                return Vec::new();
            }
            if !state.initialized {
                if state.initializing {
                    state.adapter_changed_during_init = true;
                }
                return Vec::new();
            }
            crate::backend::on_adapter_state_changed(state, events, snapshot)
        });
        execute_actions(&shared, &actions);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_nativeCompanionPresence(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    local_name: JString<'_>,
    present: jboolean,
) {
    entry("nativeCompanionPresence", &mut env, |env| {
        let Ok(address) = string_of(env, &address) else {
            return;
        };
        let local_name = if local_name.is_null() {
            None
        } else {
            string_of(env, &local_name).ok()
        };
        forward(|state, events| {
            crate::companion::publish(state, events, &address, local_name, present != 0);
        });
    });
}

fn forward_gatt_actions(
    client: ClientId,
    action: impl FnOnce(&mut crate::model::State, u64, &mut Vec<BleEvent>) -> Vec<NativeAction>,
) {
    let _guard = GattCallbackThreadGuard::enter();
    let Some(shared) = shared() else {
        return;
    };
    let actions = shared.act(|state, events| {
        if state.disposed {
            return Vec::new();
        }
        let Some(connection) = state.connection_for(client) else {
            return Vec::new();
        };
        action(state, connection, events)
    });
    execute_actions(&shared, &actions);
}

fn forward(action: impl FnOnce(&mut crate::model::State, &mut Vec<BleEvent>)) {
    if let Some(shared) = shared() {
        shared.act(|state, events| {
            if !state.disposed {
                action(state, events);
            }
        });
    }
}

fn shared() -> Option<std::sync::Arc<Shared>> {
    backend_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(Weak::upgrade)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_BlengSeam_initialize(
    mut env: JNIEnv<'_>,
    class: JClass<'_>,
    context: JObject<'_>,
) {
    entry("initialize", &mut env, |env| {
        if let Err(error) = install_context(env, &class, &context) {
            tracing::error!(
                target: "bleng_backend_android::seam",
                diagnostic = "context_not_installed",
                detail = %error,
                "the Android seam could not retain the app context"
            );
        }
    });
}

#[cfg(test)]
#[path = "jni_bridge_tests.rs"]
mod tests;
