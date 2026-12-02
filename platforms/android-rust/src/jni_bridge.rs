//! The Java seam: one context, one backend, and the framework calls the Rust core asks for.
//!
//! Kotlin/Java owns nothing here beyond `java/dev/blengine/blehub/rust/BleHubSeam.java`
//! (`dev.blengine.blehub.rust`, whose JNI entry points are the `Java_dev_blengine_blehub_rust_…`
//! functions below), which forwards `ScanCallback` results and performs the framework call this
//! module names. Identity, filtering, event shaping and failure classification stay in Rust.

use std::sync::{Mutex, OnceLock, PoisonError, Weak};

use blehub::{AdapterSnapshot, BleErrorCategory, BleEventError, BleHubError, BondState};
use jni::objects::{
    GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue, JValueOwned,
};
use jni::sys::{jboolean, jint, jlong};
use jni::{JNIEnv, JavaVM};

use crate::mapper;
use crate::model::{ScanObservation, Shared, scan_event};

/// One failure crossing the seam, classified the way the canonical contract needs it.
pub(crate) enum BridgeError {
    /// The app's `Context` was never installed (the seam was not initialized).
    Missing(String),
    /// The framework or the seam failed for another reason.
    Failed(String),
}

impl BridgeError {
    /// The operation terminal this failure becomes.
    pub(crate) fn into_event_error(self) -> BleEventError {
        let (category, message) = match self {
            Self::Missing(message) => (BleErrorCategory::InvalidState, message),
            Self::Failed(message) => (BleErrorCategory::Backend, message),
        };
        BleEventError {
            category,
            message,
            platform_details: None,
        }
    }

    /// The assembly-time refusal (a backend cannot be built without a context).
    pub(crate) fn into_hub_error(self) -> BleHubError {
        let detail = match self {
            Self::Missing(message) | Self::Failed(message) => message,
        };
        BleHubError::BackendAssembly { detail }
    }
}

fn seam_failure(operation: &str, error: jni::errors::Error) -> BridgeError {
    BridgeError::Failed(format!("{operation}: {error}"))
}

/// One failure, with a pending Java exception turned into its own text.
///
/// A thrown exception is reported as itself, not guessed at: the caller checks the permission
/// before it asks the framework to scan, so an exception here is unexpected and labelling it
/// `Permission` would hide a real defect behind a plausible one.
fn failure(env: &mut JNIEnv<'_>, operation: &str, error: jni::errors::Error) -> BridgeError {
    if !matches!(error, jni::errors::Error::JavaException) {
        return seam_failure(operation, error);
    }
    let detail = take_exception(env);
    BridgeError::Failed(format!("{operation}: {detail}"))
}

/// Reads and clears the pending exception, returning `class: message`.
fn take_exception(env: &mut JNIEnv<'_>) -> String {
    let Ok(throwable) = env.exception_occurred() else {
        return "a Java exception (unreadable)".to_owned();
    };
    let _ = env.exception_clear();
    let text = match env.call_method(&throwable, "toString", "()Ljava/lang/String;", &[]) {
        Ok(value) => match value.l() {
            Ok(value) if !value.is_null() => {
                let value = JString::from(value);
                env.get_string(&value).ok().map(String::from)
            }
            _ => None,
        },
        Err(_) => None,
    };
    text.unwrap_or_else(|| "a Java exception (no text)".to_owned())
}

fn call_int(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
    name: &str,
    context: &JObject<'_>,
    operation: &str,
) -> Result<jint, BridgeError> {
    env.call_static_method(
        class,
        name,
        "(Landroid/content/Context;)I",
        &[JValue::Object(context)],
    )
    .and_then(|value| value.i())
    .map_err(|error| failure(env, operation, error))
}

fn call_bool(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
    name: &str,
    context: &JObject<'_>,
    operation: &str,
) -> Result<bool, BridgeError> {
    env.call_static_method(
        class,
        name,
        "(Landroid/content/Context;)Z",
        &[JValue::Object(context)],
    )
    .and_then(|value| value.z())
    .map_err(|error| failure(env, operation, error))
}

/// A `String`-returning seam call; a null answer is `None`, which is what the seam reports for
/// "the platform will not say".
fn call_string(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
    name: &str,
    signature: &str,
    context: &JObject<'_>,
    operation: &str,
) -> Result<Option<String>, BridgeError> {
    let value = env
        .call_static_method(class, name, signature, &[JValue::Object(context)])
        .and_then(|value| value.l())
        .map_err(|error| failure(env, operation, error))?;
    to_string(env, &value)
}

struct Context {
    vm: JavaVM,
    /// The seam class, taken while the JVM was calling into us.
    ///
    /// It cannot be looked up with `FindClass` later: on Android that resolves through the
    /// *system* class loader unless a Java frame of the app is on the stack, so an app class is
    /// simply invisible from a callback thread. Holding the class solves it once, here.
    class: GlobalRef,
    context: GlobalRef,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// The one live backend, so a Java callback can reach the state that registered it.
static BACKEND: OnceLock<Mutex<Option<Weak<Shared>>>> = OnceLock::new();

fn backend_slot() -> &'static Mutex<Option<Weak<Shared>>> {
    BACKEND.get_or_init(|| Mutex::new(None))
}

/// Registers the backend whose scan callbacks this process forwards.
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

/// Captures the seam class and the app's `Context`. Idempotent per process.
pub fn install_context(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
    context: &JObject<'_>,
) -> Result<(), BleHubError> {
    let vm = env
        .get_java_vm()
        .map_err(|error| BridgeError::Failed(format!("cannot take the Java VM: {error}")))
        .map_err(BridgeError::into_hub_error)?;
    let class: &JObject<'_> = class;
    let class = env
        .new_global_ref(class)
        .map_err(|error| BridgeError::Failed(format!("cannot retain the seam class: {error}")))
        .map_err(BridgeError::into_hub_error)?;
    let context = env
        .new_global_ref(context)
        .map_err(|error| BridgeError::Failed(format!("cannot retain the app context: {error}")))
        .map_err(BridgeError::into_hub_error)?;
    let _ = CONTEXT.set(Context { vm, class, context });
    Ok(())
}

/// Runs `action` on this thread with the seam class and the app's `Context`.
fn with_context<T>(
    operation: &str,
    action: impl FnOnce(&mut JNIEnv<'_>, &JClass<'_>, &JObject<'_>) -> Result<T, BridgeError>,
) -> Result<T, BridgeError> {
    let Some(context) = CONTEXT.get() else {
        return Err(BridgeError::Missing(
            "the Android seam is not initialized (Java BleHubSeam.initialize was never called)"
                .to_owned(),
        ));
    };
    let mut env = context.vm.attach_current_thread().map_err(|error| {
        BridgeError::Failed(format!("{operation}: cannot attach to the JVM: {error}"))
    })?;
    // `JClass` is a transparent wrapper over `JObject`, and the cached global keeps it alive for
    // the whole call; borrowing it as a class is what `call_static_method` needs.
    let seam: &JClass<'_> = <&JClass>::from(&*context.class);
    action(&mut env, seam, &context.context)
}

/// The adapter's own answer: `None` when this device has no Bluetooth adapter.
pub(crate) fn adapter_snapshot() -> Result<AdapterSnapshot, BridgeError> {
    with_context("adapter snapshot", |env, class, context| {
        let state = call_int(env, class, "adapterState", context, "adapter state")?;
        let name = call_string(
            env,
            class,
            "adapterName",
            "(Landroid/content/Context;)Ljava/lang/String;",
            context,
            "adapter name",
        )?;
        let scan = call_bool(env, class, "hasScanPermission", context, "scan permission")?;
        let connect = call_bool(
            env,
            class,
            "hasConnectPermission",
            context,
            "connect permission",
        )?;
        Ok(mapper::adapter_snapshot(
            (state >= 0).then_some(state),
            scan,
            connect,
            name,
        ))
    })
}

/// Starts the one platform scan. `service_uuids` are canonical 128-bit strings.
pub(crate) fn start_scan(
    service_uuids: &[String],
    scan_mode: i32,
    phy: i32,
    report_delay_ms: i32,
    legacy: i32,
) -> Result<(), BridgeError> {
    with_context("start scan", |env, class, context| {
        let array = env
            .new_object_array(
                service_uuids.len() as i32,
                "java/lang/String",
                JObject::null(),
            )
            .map_err(|error| seam_failure("scan filter", error))?;
        for (index, uuid) in service_uuids.iter().enumerate() {
            let value = env
                .new_string(uuid)
                .map_err(|error| seam_failure("scan filter", error))?;
            env.set_object_array_element(&array, index as i32, value)
                .map_err(|error| seam_failure("scan filter", error))?;
        }
        if let Err(error) = env.call_static_method(
            class,
            "startScan",
            "(Landroid/content/Context;[Ljava/lang/String;IIII)V",
            &[
                JValue::Object(context),
                JValue::Object(&array),
                JValue::Int(scan_mode),
                JValue::Int(phy),
                JValue::Int(report_delay_ms),
                JValue::Int(legacy),
            ],
        ) {
            return Err(failure(env, "startScan", error));
        }
        Ok(())
    })
}

pub(crate) fn stop_scan() -> Result<(), BridgeError> {
    with_context("stop scan", |env, class, _context| {
        if let Err(error) = env.call_static_method(class, "stopScan", "()V", &[]) {
            return Err(failure(env, "stopScan", error));
        }
        Ok(())
    })
}

/// Connects one address. The framework reports the outcome through the callback, which for a
/// standing request can be much later than this call.
pub(crate) fn connect_gatt(
    address: &str,
    connection: u64,
    auto_connect: bool,
) -> Result<(), BridgeError> {
    with_context("connect", |env, class, context| {
        let address = env
            .new_string(address)
            .map_err(|error| seam_failure("connect address", error))?;
        let started = env
            .call_static_method(
                class,
                "connectGatt",
                "(Landroid/content/Context;Ljava/lang/String;JZ)Z",
                &[
                    JValue::Object(context),
                    JValue::Object(&address),
                    JValue::Long(connection as i64),
                    JValue::Bool(auto_connect.into()),
                ],
            )
            .and_then(|value| value.z())
            .map_err(|error| failure(env, "connect", error))?;
        if started {
            Ok(())
        } else {
            Err(BridgeError::Failed(
                "connectGatt: the framework refused the client".to_owned(),
            ))
        }
    })
}

/// Drops one link and releases the framework client.
pub(crate) fn close_gatt(connection: u64) -> Result<(), BridgeError> {
    with_context("close", |env, class, _context| {
        env.call_static_method(
            class,
            "closeGatt",
            "(J)V",
            &[JValue::Long(connection as i64)],
        )
        .map_err(|error| failure(env, "closeGatt", error))?;
        Ok(())
    })
}

/// Asks the framework to end one link, leaving the client registered for its state change.
pub(crate) fn disconnect_gatt(connection: u64) -> Result<(), BridgeError> {
    with_context("disconnect", |env, class, _context| {
        env.call_static_method(
            class,
            "disconnectGatt",
            "(J)V",
            &[JValue::Long(connection as i64)],
        )
        .map_err(|error| failure(env, "disconnectGatt", error))?;
        Ok(())
    })
}

pub(crate) fn discover_services(connection: u64) -> Result<(), BridgeError> {
    dispatch_bool(connection, "discoverServices", "discovery")
}

pub(crate) fn read_characteristic(connection: u64, instance: i32) -> Result<(), BridgeError> {
    with_context("read", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "readCharacteristic",
            "(JI)Z",
            &[JValue::Long(connection as i64), JValue::Int(instance)],
        );
        accept_bool(env, "readCharacteristic", "read", called)
    })
}

pub(crate) fn write_characteristic(
    connection: u64,
    instance: i32,
    value: &[u8],
    without_response: bool,
) -> Result<(), BridgeError> {
    with_context("write", |env, class, _context| {
        let bytes = env
            .byte_array_from_slice(value)
            .map_err(|error| seam_failure("write value", error))?;
        // The seam picks the framework's `WRITE_TYPE_*` constant from this flag; the values are
        // not the obvious ones, and a mirrored integer here once sent every acknowledged write as
        // a Write Command.
        let called = env.call_static_method(
            class,
            "writeCharacteristic",
            "(JI[BZ)Z",
            &[
                JValue::Long(connection as i64),
                JValue::Int(instance),
                JValue::Object(&bytes),
                JValue::Bool(without_response.into()),
            ],
        );
        accept_bool(env, "writeCharacteristic", "write", called)
    })
}

/// One place decides what a framework refusal says, so the seam cannot describe the same answer
/// two ways (a per-call message or a bogus success).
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

fn dispatch_bool(connection: u64, method: &str, operation: &str) -> Result<(), BridgeError> {
    with_context(operation, |env, class, _context| {
        let called =
            env.call_static_method(class, method, "(J)Z", &[JValue::Long(connection as i64)]);
        accept_bool(env, method, operation, called)
    })
}

pub(crate) fn read_rssi(connection: u64) -> Result<(), BridgeError> {
    dispatch_bool(connection, "readRssi", "read rssi")
}

pub(crate) fn request_mtu(connection: u64, mtu: u16) -> Result<(), BridgeError> {
    with_context("request mtu", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "requestMtu",
            "(JI)Z",
            &[JValue::Long(connection as i64), JValue::Int(i32::from(mtu))],
        );
        accept_bool(env, "requestMtu", "request mtu", called)
    })
}

pub(crate) fn set_characteristic_notification(
    connection: u64,
    instance: i32,
    enable: bool,
) -> Result<(), BridgeError> {
    with_context("set notifications", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "setCharacteristicNotification",
            "(JIZ)Z",
            &[
                JValue::Long(connection as i64),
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
    connection: u64,
    instance: i32,
    descriptor: i32,
) -> Result<(), BridgeError> {
    dispatch_descriptor_bool(
        connection,
        "readDescriptor",
        instance,
        descriptor,
        "read descriptor",
    )
}

pub(crate) fn write_descriptor(
    connection: u64,
    instance: i32,
    descriptor: i32,
    value: &[u8],
) -> Result<(), BridgeError> {
    with_context("write descriptor", |env, class, _context| {
        let bytes = env
            .byte_array_from_slice(value)
            .map_err(|error| seam_failure("descriptor value", error))?;
        let called = env.call_static_method(
            class,
            "writeDescriptor",
            "(JII[B)Z",
            &[
                JValue::Long(connection as i64),
                JValue::Int(instance),
                JValue::Int(descriptor),
                JValue::Object(&bytes),
            ],
        );
        accept_bool(env, "writeDescriptor", "write descriptor", called)
    })
}

pub(crate) fn request_connection_priority(
    connection: u64,
    priority: i32,
) -> Result<(), BridgeError> {
    with_context("connection priority", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "requestConnectionPriority",
            "(JI)Z",
            &[JValue::Long(connection as i64), JValue::Int(priority)],
        );
        accept_bool(
            env,
            "requestConnectionPriority",
            "connection priority",
            called,
        )
    })
}

/// Invalidate the platform's cached topology. `BluetoothGatt.refresh()` is a hidden API, so a
/// platform that does not expose it becomes a typed refusal instead of a silent no-op.
pub(crate) fn refresh_gatt(connection: u64) -> Result<(), BridgeError> {
    with_context("refresh gatt", |env, class, _context| {
        let called = env.call_static_method(
            class,
            "refreshGatt",
            "(J)Z",
            &[JValue::Long(connection as i64)],
        );
        accept_bool(env, "refreshGatt", "refresh gatt", called)
    })
}

// ---- system device table and bonding ----------------------------------------------------------

/// The framework's whole device table in one call: connected and bonded rows, each with the name
/// it reports.
///
/// The seam encodes it (`BleHubSeam.deviceRecords`); `mapper::device_records` decodes and
/// bounds-checks it. Reading addresses, then a name per address, would be one crossing per row and
/// would walk the platform's device list twice.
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
            .map_err(|error| seam_failure("device address", error))?;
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

/// The platform's bond state for one address, or `None` when it reported no state the contract names.
pub(crate) fn bond_state(address: &str) -> Result<Option<BondState>, BridgeError> {
    with_context("bond state", |env, class, context| {
        let value = env
            .new_string(address)
            .map_err(|error| seam_failure("device address", error))?;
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

pub(crate) fn create_bond(address: &str) -> Result<(), BridgeError> {
    address_bool("createBond", "create bond", address)
}

pub(crate) fn remove_bond(address: &str) -> Result<(), BridgeError> {
    address_bool("removeBond", "remove bond", address)
}

/// Starts the seam's bond-state receiver; idempotent in the seam.
pub(crate) fn watch_bonds() -> Result<(), BridgeError> {
    with_context("watch bonds", |env, class, context| {
        let watching = env
            .call_static_method(
                class,
                "watchBonds",
                "(Landroid/content/Context;)Z",
                &[JValue::Object(context)],
            )
            .and_then(|value| value.z())
            .map_err(|error| failure(env, "watchBonds", error))?;
        if watching {
            Ok(())
        } else {
            Err(BridgeError::Failed(
                "watchBonds: the platform refused the bond-state receiver".to_owned(),
            ))
        }
    })
}

/// Releases the bond-state receiver. Best effort: a failure here has no operation to fail.
pub(crate) fn unwatch_bonds() {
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

fn address_bool(method: &str, operation: &str, address: &str) -> Result<(), BridgeError> {
    with_context(operation, |env, class, context| {
        let value = env
            .new_string(address)
            .map_err(|error| seam_failure("device address", error))?;
        let called = env.call_static_method(
            class,
            method,
            "(Landroid/content/Context;Ljava/lang/String;)Z",
            &[JValue::Object(context), JValue::Object(&value)],
        );
        accept_bool(env, method, operation, called)
    })
}

fn dispatch_descriptor_bool(
    connection: u64,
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
                JValue::Long(connection as i64),
                JValue::Int(instance),
                JValue::Int(descriptor),
            ],
        );
        accept_bool(env, method, operation, called)
    })
}

// ---- discovered topology: pulled once per discovery ------------------------------------------

/// The peer's whole attribute table in one call.
///
/// The seam encodes it (`BleHubSeam.topology`); `mapper::topology` decodes and bounds-checks it.
/// One crossing instead of one per field keeps discovery cost independent of the peer's table size.
pub(crate) fn topology(connection: u64) -> Result<Vec<u8>, BridgeError> {
    with_context("topology", |env, class, _context| {
        let value = env
            .call_static_method(
                class,
                "topology",
                "(J)[B",
                &[JValue::Long(connection as i64)],
            )
            .and_then(|value| value.l())
            .map_err(|error| failure(env, "topology", error))?;
        byte_array(env, &value)
    })
}

// ---- the removed helper family ---------------------------------------------------------------

fn to_string(env: &mut JNIEnv<'_>, value: &JObject<'_>) -> Result<Option<String>, BridgeError> {
    if value.is_null() {
        return Ok(None);
    }
    let value: &JString<'_> = <&JString>::from(value);
    let text = env
        .get_string(value)
        .map_err(|error| seam_failure("string result", error))?;
    Ok(Some(text.into()))
}

fn byte_array(env: &mut JNIEnv<'_>, value: &JObject<'_>) -> Result<Vec<u8>, BridgeError> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = <&JByteArray>::from(value);
    env.convert_byte_array(array)
        .map_err(|error| seam_failure("byte array", error))
}

/// One forwarded `ScanCallback.onScanResult`, as the Java seam's native method.
///
/// A callback that arrives after `dispose` finds no backend and is dropped: the seam keeps no
/// second copy of the scan state, so there is nothing to resume or replay.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeScanResult(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    name: JString<'_>,
    rssi: jint,
    connectable: jboolean,
    services: JObjectArray<'_>,
    manufacturer: JByteArray<'_>,
    service_data: JByteArray<'_>,
) {
    let Ok(identity) = string_of(&mut env, &address) else {
        return;
    };
    let local_name = string_of(&mut env, &name).ok();
    let service_uuids = string_array(&mut env, &services).unwrap_or_default();
    let manufacturer_data = if manufacturer.is_null() {
        Vec::new()
    } else {
        env.convert_byte_array(&manufacturer)
            .map(|blob| crate::mapper::manufacturer_entries(&blob))
            .unwrap_or_default()
    };
    let service_data = if service_data.is_null() {
        Vec::new()
    } else {
        env.convert_byte_array(&service_data)
            .map(|blob| crate::mapper::service_entries(&blob))
            .unwrap_or_default()
    };
    let Some(shared) = backend_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(Weak::upgrade)
    else {
        return;
    };
    // Android reports RSSI as an int in the i8 range; the canonical record keeps i16 so a value
    // outside it is never truncated silently.
    let rssi = i16::try_from(rssi).ok();
    shared.act(|state, events| {
        let observation = ScanObservation {
            identity: &identity,
            local_name: local_name.as_deref(),
            service_uuids: &service_uuids,
            manufacturer_data: &manufacturer_data,
            service_data: &service_data,
            rssi,
            connectable: (connectable != 0).then_some(true),
        };
        if let Some(event) = scan_event(state, &observation) {
            events.push(event);
        }
    });
}

/// One `BluetoothGattCallback` result: the linked state.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeConnectionState(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    status: jint,
    new_state: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_connection_state(state, connection as u64, status, new_state, events);
    });
}

/// One `BluetoothGattCallback` result: services discovered.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeServicesDiscovered(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    status: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_services_discovered(state, connection as u64, status, events);
    });
}

/// One `BluetoothGattCallback` result: a characteristic read.
///
/// The value rides the callback. The deprecated overload hands it to the seam as
/// `characteristic.getValue()`, the API 33+ overload passes it directly, so neither has to re-enter
/// Java afterwards (which meant a second crossing and a full walk of the attribute table).
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeCharacteristicRead(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    instance: jint,
    status: jint,
    value: JByteArray<'_>,
) {
    let value = callback_bytes(&env, &value);
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_characteristic_read(
            state,
            connection as u64,
            instance,
            status,
            value,
            events,
        );
    });
}

/// One `BluetoothGattCallback` result: a characteristic write.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeCharacteristicWrite(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    instance: jint,
    status: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_characteristic_write(state, connection as u64, instance, status, events);
    });
}

/// One `BluetoothGattCallback` result: link RSSI. No command owns it yet, so it is a diagnostic.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeRssi(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    rssi: jint,
    status: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    // Android reports RSSI as an int in the i8 range; the canonical record keeps i16 so a value
    // outside it is never truncated silently.
    let rssi = i16::try_from(rssi).unwrap_or_default();
    shared.act(|state, events| {
        crate::gatt::on_rssi(state, connection as u64, rssi, status, events);
    });
}

/// One `BluetoothGattCallback` result: the negotiated MTU.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeMtu(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    mtu: jint,
    status: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    let mtu = u16::try_from(mtu).unwrap_or_default();
    shared.act(|state, events| {
        crate::gatt::on_mtu(state, connection as u64, mtu, status, events);
    });
}

/// One `BluetoothGattCallback` result: a descriptor read.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeDescriptorRead(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    instance: jint,
    descriptor: jint,
    status: jint,
    value: JByteArray<'_>,
) {
    let value = callback_bytes(&env, &value);
    let Some(shared) = shared() else {
        return;
    };
    let target = crate::gatt::DescriptorTarget {
        characteristic_instance: instance,
        descriptor_index: descriptor,
    };
    shared.act(|state, events| {
        crate::gatt::on_descriptor_read(state, connection as u64, target, status, value, events);
    });
}

/// One callback array as bytes; a null array is an empty value, not an error.
fn callback_bytes(env: &JNIEnv<'_>, value: &JByteArray<'_>) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    env.convert_byte_array(value).unwrap_or_default()
}

/// One `BluetoothGattCallback` result: a descriptor write, including a subscription's
/// client-characteristic-configuration write.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeDescriptorWrite(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    instance: jint,
    descriptor: jint,
    status: jint,
) {
    let Some(shared) = shared() else {
        return;
    };
    let target = crate::gatt::DescriptorTarget {
        characteristic_instance: instance,
        descriptor_index: descriptor,
    };
    shared.act(|state, events| {
        crate::gatt::on_descriptor_write(state, connection as u64, target, status, events);
    });
}

/// One value the peer pushed on a subscribed characteristic.
///
/// The framework calls the value-carrying overload on API 33+ and the deprecated one below it; the
/// seam forwards whichever fired, so this arrives once per notification, not twice.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeNotification(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    connection: jlong,
    instance: jint,
    value: JByteArray<'_>,
) {
    let value = callback_bytes(&env, &value);
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_characteristic_changed(state, connection as u64, instance, value, events);
    });
}

/// One platform bond-state broadcast, forwarded by the seam's receiver.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_nativeBondState(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    native_state: jint,
) {
    let Ok(address) = string_of(&mut env, &address) else {
        return;
    };
    let Some(shared) = shared() else {
        return;
    };
    shared.act(|state, events| {
        crate::gatt::on_bond_state(state, &address, native_state, events);
    });
}

/// The one live backend, if a callback can reach it.
fn shared() -> Option<std::sync::Arc<Shared>> {
    backend_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(Weak::upgrade)
}

fn string_of(env: &mut JNIEnv<'_>, value: &JString<'_>) -> Result<String, ()> {
    if value.is_null() {
        return Err(());
    }
    env.get_string(value).map(Into::into).map_err(|_| ())
}

fn string_array(env: &mut JNIEnv<'_>, values: &JObjectArray<'_>) -> Result<Vec<String>, ()> {
    if values.is_null() {
        return Ok(Vec::new());
    }
    let length = env.get_array_length(values).map_err(|_| ())?;
    let mut out = Vec::with_capacity(length.max(0) as usize);
    for index in 0..length {
        let element = env
            .get_object_array_element(values, index)
            .map_err(|_| ())?;
        if let Ok(text) = string_of(env, &JString::from(element)) {
            out.push(text);
        }
    }
    Ok(out)
}

/// The seam's own initialization entry: Java calls `BleHubSeam.initialize(context)` once.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_blehub_rust_BleHubSeam_initialize(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    context: JObject<'_>,
) {
    if let Err(error) = install_context(&mut env, &_class, &context) {
        tracing::error!(
            target: "blehub_android::seam",
            diagnostic = "context_not_installed",
            detail = %error,
            "the Android seam could not retain the app context"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::BridgeError;
    use blehub::BleErrorCategory;

    #[test]
    fn a_missing_context_is_an_invalid_state_terminal() {
        let error = BridgeError::Missing("no context".to_owned()).into_event_error();
        assert_eq!(error.category, BleErrorCategory::InvalidState);
        assert_eq!(error.message, "no context");
    }

    #[test]
    fn everything_else_is_a_backend_failure() {
        let error = BridgeError::Failed("boom".to_owned()).into_event_error();
        assert_eq!(error.category, BleErrorCategory::Backend);
    }
}
