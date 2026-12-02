// The Java half of the Rust Android backend (`platforms/android-rust`).
//
// Android exposes BLE only through these framework classes, so the seam is not removable — but it
// is mechanical on purpose: it forwards `ScanCallback`/`BluetoothGattCallback` results to Rust and
// performs the one framework call Rust asks for. Identity, filtering, event shaping, failure
// classification and the per-link operation queue all live in Rust; nothing here decides what a
// result means or when to try again.
//
// One backend per process: the scanner, the callback and the connection table are static because
// the radio is.

package dev.blengine.blehub.rust;

import android.Manifest;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanFilter;
import android.bluetooth.le.ScanRecord;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.ParcelUuid;
import android.util.Log;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class BleHubSeam {
    private static final String TAG = "BleHubSeam";
    /** `BluetoothAdapter.STATE_UNKNOWN`; the framework's own answer when it cannot say. */
    private static final int STATE_UNKNOWN = 0;
    /** Not a framework constant: this device has no Bluetooth adapter at all. */
    private static final int NO_ADAPTER = -1;

    private static BluetoothLeScanner scanner;
    private static ScanCallback callback;
    /** The radio's live links, keyed by the connection id Rust allocated. */
    private static final Map<Long, BluetoothGatt> gatts = new HashMap<>();

    private BleHubSeam() {}

    /** Retains the app's context for every later framework call. Idempotent in Rust. */
    public static native void initialize(Context context);

    // ---- callbacks (Java -> Rust) -------------------------------------------------------------

    private static native void nativeScanResult(
            String address,
            String name,
            int rssi,
            boolean connectable,
            String[] serviceUuids,
            byte[] manufacturerData,
            byte[] serviceData);

    private static native void nativeConnectionState(long connection, int status, int newState);

    private static native void nativeServicesDiscovered(long connection, int status);

    private static native void nativeCharacteristicRead(
            long connection, int instance, int status, byte[] value);

    private static native void nativeCharacteristicWrite(long connection, int instance, int status);

    private static native void nativeRssi(long connection, int rssi, int status);

    private static native void nativeMtu(long connection, int mtu, int status);

    private static native void nativeDescriptorRead(
            long connection, int instance, int descriptor, int status, byte[] value);

    private static native void nativeDescriptorWrite(
            long connection, int instance, int descriptor, int status);

    private static native void nativeNotification(long connection, int instance, byte[] value);

    private static native void nativeBondState(String address, int state);

    // ---- adapter ------------------------------------------------------------------------------

    private static BluetoothAdapter adapter(Context context) {
        BluetoothManager manager =
                (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
        return manager == null ? null : manager.getAdapter();
    }

    /** The adapter's state constant, or {@link #NO_ADAPTER} when this device has none. */
    public static int adapterState(Context context) {
        BluetoothAdapter adapter = adapter(context);
        if (adapter == null) {
            return NO_ADAPTER;
        }
        try {
            return adapter.getState();
        } catch (SecurityException denied) {
            // Denied, not off: the authorization answer says why, and "unknown" is the only state
            // this method may claim when the framework refused to answer.
            return STATE_UNKNOWN;
        }
    }

    /** The adapter's name, or null when the platform will not say (no permission, no adapter). */
    public static String adapterName(Context context) {
        BluetoothAdapter adapter = adapter(context);
        if (adapter == null) {
            return null;
        }
        try {
            return adapter.getName();
        } catch (SecurityException denied) {
            return null;
        }
    }

    public static boolean hasScanPermission(Context context) {
        return hasPermission(context, scanPermission());
    }

    public static boolean hasConnectPermission(Context context) {
        return hasPermission(context, connectPermission());
    }

    // ---- scan ---------------------------------------------------------------------------------

    /**
     * Starts one scan. `serviceUuids` are canonical 128-bit strings; an empty array scans
     * everything, which is what the caller asked for.
     *
     * `scanMode`, `phy` and `legacy` are `-1` when the caller kept the default, `reportDelayMs` is
     * the caller's batch delay. They are scanner hints only: what counts as a match is decided in
     * Rust, so a platform that ignores one of them changes how fast it reports, never what it
     * reports.
     */
    public static void startScan(
            Context context,
            String[] serviceUuids,
            int scanMode,
            int phy,
            int reportDelayMs,
            int legacy) {
        BluetoothAdapter adapter = adapter(context);
        if (adapter == null) {
            throw new IllegalStateException("this device has no Bluetooth adapter");
        }
        stopScan();
        BluetoothLeScanner started = adapter.getBluetoothLeScanner();
        if (started == null) {
            throw new IllegalStateException("the Bluetooth scanner is unavailable");
        }
        List<ScanFilter> filters = new ArrayList<>();
        if (serviceUuids != null) {
            for (String uuid : serviceUuids) {
                // Rust sends the canonical text; the platform's parser is the only place that
                // knows how to turn it back into a UUID, so nothing normalizes it here.
                filters.add(
                        new ScanFilter.Builder().setServiceUuid(ParcelUuid.fromString(uuid)).build());
            }
        }
        ScanSettings.Builder settings =
                new ScanSettings.Builder()
                        .setScanMode(
                                scanMode < 0 ? ScanSettings.SCAN_MODE_LOW_LATENCY : scanMode)
                        .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES);
        if (reportDelayMs > 0) {
            settings.setReportDelay(reportDelayMs);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && phy >= 0) {
            settings.setPhy(phy);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1 && legacy >= 0) {
            settings.setLegacy(legacy == 1);
        }
        ScanCallback forwarding = new ForwardingCallback();
        // Assigned only after startScan accepted it, so a throw leaves no half-installed state.
        started.startScan(filters.isEmpty() ? null : filters, settings.build(), forwarding);
        scanner = started;
        callback = forwarding;
    }

    /** Stops the scan this class started; a second call is a no-op. */
    public static void stopScan() {
        BluetoothLeScanner stopped = scanner;
        ScanCallback forwarding = callback;
        scanner = null;
        callback = null;
        if (stopped == null || forwarding == null) {
            return;
        }
        try {
            stopped.stopScan(forwarding);
        } catch (IllegalStateException | SecurityException error) {
            // The radio went away or the permission did; Rust has already retired its scan, and a
            // teardown that throws must not turn into a second failure.
            Log.w(TAG, "stopScan: " + error);
        }
    }

    private static void forward(ScanResult result) {
        if (result == null || result.getDevice() == null) {
            return;
        }
        String address = result.getDevice().getAddress();
        String name = result.getScanRecord() == null ? null : result.getScanRecord().getDeviceName();
        List<ParcelUuid> services =
                result.getScanRecord() == null ? null : result.getScanRecord().getServiceUuids();
        String[] uuids;
        if (services == null) {
            uuids = new String[0];
        } else {
            uuids = new String[services.size()];
            for (int index = 0; index < services.size(); index++) {
                uuids[index] = services.get(index).getUuid().toString();
            }
        }
        boolean connectable = true;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            connectable = result.isConnectable();
        }
        nativeScanResult(
                address,
                name,
                result.getRssi(),
                connectable,
                uuids,
                manufacturerEntries(result.getScanRecord()),
                serviceDataEntries(result.getScanRecord()));
    }

    /**
     * The advertisement's service-data sections, in the one encoding Rust reads.
     *
     * `[uuidLength: 1 byte][uuid text: uuidLength bytes][length: 1 byte][payload: length bytes]`,
     * repeated. The framework keys these by `ParcelUuid`, so the text is the canonical 36-character
     * form regardless of whether the peer sent the 16-bit or the 128-bit one — the same shape every
     * other UUID on this seam has.
     */
    private static byte[] serviceDataEntries(ScanRecord record) {
        Map<ParcelUuid, byte[]> entries = record == null ? null : record.getServiceData();
        if (entries == null || entries.isEmpty()) {
            return new byte[0];
        }
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        java.nio.charset.Charset ascii = java.nio.charset.StandardCharsets.US_ASCII;
        for (Map.Entry<ParcelUuid, byte[]> entry : entries.entrySet()) {
            if (entry.getKey() == null) {
                continue;
            }
            byte[] text = entry.getKey().getUuid().toString().getBytes(ascii);
            byte[] payload = entry.getValue();
            if (payload == null || payload.length > 255 || text.length > 127) {
                // The encoding carries one-byte lengths; dropping is the only alternative to
                // truncating a value the peer did send.
                continue;
            }
            out.write(text.length);
            out.write(text, 0, text.length);
            out.write(payload.length);
            out.write(payload, 0, payload.length);
        }
        return out.toByteArray();
    }

    /**
     * The advertisement's manufacturer sections, in the one encoding Rust reads.
     *
     * `[companyId: 2 bytes little-endian][length: 1 byte][payload: length bytes]`, repeated. A
     * section longer than 255 bytes is dropped rather than truncated: the seam cannot shorten a
     * peer's data without inventing a value it did not send.
     */
    private static byte[] manufacturerEntries(ScanRecord record) {
        android.util.SparseArray<byte[]> entries =
                record == null ? null : record.getManufacturerSpecificData();
        if (entries == null || entries.size() == 0) {
            return new byte[0];
        }
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        for (int index = 0; index < entries.size(); index++) {
            int company = entries.keyAt(index);
            byte[] payload = entries.valueAt(index);
            if (payload == null || payload.length > 255) {
                continue;
            }
            out.write(company & 0xff);
            out.write((company >> 8) & 0xff);
            out.write(payload.length);
            out.write(payload, 0, payload.length);
        }
        return out.toByteArray();
    }

    private static final class ForwardingCallback extends ScanCallback {
        @Override
        public void onScanResult(int callbackType, ScanResult result) {
            forward(result);
        }

        @Override
        public void onBatchScanResults(List<ScanResult> results) {
            for (ScanResult result : results) {
                forward(result);
            }
        }

        @Override
        public void onScanFailed(int errorCode) {
            // The scan itself failed; Rust's own scan state is retired by the caller that observes
            // the platform, so this is a diagnostic and not a second state machine.
            Log.w(TAG, "scan failed: " + errorCode);
        }
    }

    // ---- connections --------------------------------------------------------------------------

    /**
     * Connects one address. `connection` is the id Rust allocated for this link.
     *
     * `autoConnect` hands the wait to the controller: the framework keeps looking for the peer and
     * connects when it appears, so the state change can arrive much later than this call. That is
     * the platform's standing-link behaviour, not a retry loop in Rust.
     */
    @SuppressWarnings("deprecation") // the transport overload is the only one below API 33
    public static boolean connectGatt(
            Context context, String address, long connection, boolean autoConnect) {
        BluetoothAdapter adapter = adapter(context);
        if (adapter == null) {
            throw new IllegalStateException("this device has no Bluetooth adapter");
        }
        BluetoothDevice device = adapter.getRemoteDevice(address);
        BluetoothGatt gatt = device.connectGatt(context, autoConnect, new GattBridge(connection),
                BluetoothDevice.TRANSPORT_LE);
        if (gatt == null) {
            return false;
        }
        gatts.put(connection, gatt);
        return true;
    }

    /** Drops one link and releases the framework client. */
    public static void closeGatt(long connection) {
        BluetoothGatt gatt = gatts.remove(connection);
        if (gatt == null) {
            return;
        }
        try {
            gatt.disconnect();
        } catch (IllegalStateException | SecurityException error) {
            Log.w(TAG, "disconnect: " + error);
        }
        try {
            gatt.close();
        } catch (IllegalStateException | SecurityException error) {
            Log.w(TAG, "close: " + error);
        }
    }

    /**
     * Asks the framework to end one link without releasing the client.
     *
     * The client must stay registered, because the platform's own
     * `onConnectionStateChange(STATE_DISCONNECTED)` is the only thing that may publish the link's
     * terminal. `closeGatt` unregisters the client, and a client closed before the state change
     * never receives it — the link then looks alive until its watchdog expires.
     */
    public static void disconnectGatt(long connection) {
        BluetoothGatt gatt = gatts.get(connection);
        if (gatt == null) {
            return;
        }
        try {
            gatt.disconnect();
        } catch (IllegalStateException | SecurityException error) {
            Log.w(TAG, "disconnect: " + error);
        }
    }

    public static boolean discoverServices(long connection) {
        BluetoothGatt gatt = gatts.get(connection);
        return gatt != null && gatt.discoverServices();
    }

    public static boolean readCharacteristic(long connection, int instance) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattCharacteristic characteristic =
                gatt == null ? null : characteristic(gatt, instance);
        return characteristic != null && gatt.readCharacteristic(characteristic);
    }

    @SuppressWarnings("deprecation") // the value-carrying overload needs a newer API level
    public static boolean writeCharacteristic(
            long connection, int instance, byte[] value, boolean withoutResponse) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattCharacteristic characteristic =
                gatt == null ? null : characteristic(gatt, instance);
        if (characteristic == null) {
            return false;
        }
        // The framework's own constants decide the ATT opcode: `WRITE_TYPE_DEFAULT` is a Write
        // Request the peer acknowledges, `WRITE_TYPE_NO_RESPONSE` is a Write Command it does not.
        // The values are not the obvious ones (no-response is 1, default is 2), so they are named
        // here where the framework defines them rather than mirrored as bare integers in Rust.
        characteristic.setWriteType(
                withoutResponse
                        ? BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                        : BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT);
        characteristic.setValue(value);
        return gatt.writeCharacteristic(characteristic);
    }

    public static boolean readRssi(long connection) {
        BluetoothGatt gatt = gatts.get(connection);
        return gatt != null && gatt.readRemoteRssi();
    }

    public static boolean requestMtu(long connection, int mtu) {
        BluetoothGatt gatt = gatts.get(connection);
        return gatt != null && gatt.requestMtu(mtu);
    }

    /**
     * Registers (or drops) this client's local interest in a characteristic's pushes.
     *
     * The registration is only half a subscription: the peer starts sending once the
     * client-characteristic-configuration descriptor is written, and that write is the operation
     * Rust watches. Nothing here decides which mode to ask for.
     */
    public static boolean setCharacteristicNotification(
            long connection, int instance, boolean enable) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattCharacteristic characteristic =
                gatt == null ? null : characteristic(gatt, instance);
        return characteristic != null && gatt.setCharacteristicNotification(characteristic, enable);
    }

    // ---- descriptors --------------------------------------------------------------------------
    //
    // Android exposes no descriptor instance id, so a descriptor is addressed by its owning
    // characteristic's instance id plus its own index inside that characteristic. Both come from
    // the topology Rust pulled after discovery.

    public static boolean readDescriptor(long connection, int instance, int descriptor) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattDescriptor target = gatt == null ? null : descriptor(gatt, instance, descriptor);
        return target != null && gatt.readDescriptor(target);
    }

    @SuppressWarnings("deprecation") // the value-carrying overload needs a newer API level
    public static boolean writeDescriptor(
            long connection, int instance, int descriptor, byte[] value) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattDescriptor target = gatt == null ? null : descriptor(gatt, instance, descriptor);
        if (target == null) {
            return false;
        }
        target.setValue(value);
        return gatt.writeDescriptor(target);
    }

    /** Finds one descriptor by its owning characteristic's instance id and its own index. */
    private static BluetoothGattDescriptor descriptor(BluetoothGatt gatt, int instance, int index) {
        BluetoothGattCharacteristic characteristic = characteristic(gatt, instance);
        if (characteristic == null) {
            return null;
        }
        List<BluetoothGattDescriptor> list = characteristic.getDescriptors();
        if (index < 0 || index >= list.size()) {
            return null;
        }
        return list.get(index);
    }

    public static boolean requestConnectionPriority(long connection, int priority) {
        BluetoothGatt gatt = gatts.get(connection);
        return gatt != null && gatt.requestConnectionPriority(priority);
    }

    /**
     * Invalidates the platform's cached topology. `BluetoothGatt.refresh()` is a hidden API, so it is
     * resolved once and a platform that does not expose it answers `false` — a typed refusal in
     * Rust, never a silent "refreshed".
     */
    public static boolean refreshGatt(long connection) {
        BluetoothGatt gatt = gatts.get(connection);
        if (gatt == null) {
            return false;
        }
        java.lang.reflect.Method method = gattRefreshMethod;
        if (method == null) {
            method = resolveRefresh();
            gattRefreshMethod = method;
        }
        if (method == null) {
            return false;
        }
        try {
            return Boolean.TRUE.equals(method.invoke(gatt));
        } catch (IllegalAccessException | java.lang.reflect.InvocationTargetException error) {
            Log.w(TAG, "refresh: " + error);
            return false;
        }
    }

    private static java.lang.reflect.Method resolveRefresh() {
        try {
            return BluetoothGatt.class.getMethod("refresh");
        } catch (NoSuchMethodException error) {
            Log.w(TAG, "refresh is not available: " + error);
            return null;
        }
    }

    /** The reflection handle for the hidden `refresh()`; resolved on first use. */
    private static java.lang.reflect.Method gattRefreshMethod;

    // ---- system inventory ----------------------------------------------------------------------
    //
    // Read-only answers. Rust owns the keys it hands out; the seam only reports what the platform
    // knows. Every call takes the app's context because the seam keeps none of its own — Rust
    // holds the one `GlobalRef`.

    private static final int FLAG_CONNECTED = 1;
    private static final int FLAG_BONDED = 2;
    /** A length no name can have: the framework gave no name (an empty name is length 0). */
    private static final int NO_NAME = 0xFF;

    /** One device the platform holds, with the per-record facts an inventory row needs. */
    private static final class DeviceRow {
        final BluetoothDevice device;
        int flags;

        DeviceRow(BluetoothDevice device) {
            this.device = device;
        }
    }

    /**
     * Every device the platform holds, keyed by address.
     *
     * One platform query serves both the inventory and the adoption check, so "the platform knows
     * this peer" has exactly one definition: it appears in this table.
     */
    private static java.util.LinkedHashMap<String, DeviceRow> deviceRows(Context context) {
        java.util.LinkedHashMap<String, DeviceRow> rows = new java.util.LinkedHashMap<>();
        BluetoothManager manager = bluetoothManager(context);
        if (manager != null) {
            try {
                for (BluetoothDevice device : manager.getConnectedDevices(BluetoothProfile.GATT)) {
                    remember(rows, device, FLAG_CONNECTED);
                }
            } catch (SecurityException denied) {
                Log.w(TAG, "connected devices: " + denied);
            }
        }
        BluetoothAdapter value = adapter(context);
        if (value != null) {
            try {
                for (BluetoothDevice device : value.getBondedDevices()) {
                    remember(rows, device, FLAG_BONDED);
                }
            } catch (SecurityException denied) {
                Log.w(TAG, "bonded devices: " + denied);
            }
        }
        return rows;
    }

    private static void remember(
            java.util.Map<String, DeviceRow> rows, BluetoothDevice device, int flag) {
        if (device == null) {
            return;
        }
        String address = device.getAddress();
        DeviceRow row = rows.get(address);
        if (row == null) {
            row = new DeviceRow(device);
            rows.put(address, row);
        }
        row.flags |= flag;
    }

    /**
     * The platform's whole device table, in the one encoding Rust reads.
     *
     * Same rule as `topology`: one crossing for the table, decoded and bounds-checked in Rust
     * (`mapper::device_records`, which also owns the layout). Reading a name per address would be
     * one crossing per row and would walk the platform's device lists twice.
     */
    public static byte[] deviceRecords(Context context) {
        java.util.LinkedHashMap<String, DeviceRow> rows = deviceRows(context);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        java.io.DataOutputStream out = new java.io.DataOutputStream(bytes);
        try {
            out.writeShort(rows.size());
            for (java.util.Map.Entry<String, DeviceRow> entry : rows.entrySet()) {
                byte[] address =
                        entry.getKey().getBytes(java.nio.charset.StandardCharsets.US_ASCII);
                out.writeByte(address.length);
                out.write(address, 0, address.length);
                byte[] name = displayName(entry.getValue().device);
                if (name == null || name.length >= NO_NAME) {
                    out.writeByte(NO_NAME);
                } else {
                    out.writeByte(name.length);
                    out.write(name, 0, name.length);
                }
                out.writeByte(entry.getValue().flags);
            }
            out.flush();
        } catch (java.io.IOException error) {
            // A ByteArrayOutputStream cannot fail; a broken pipe here would mean the JVM is gone.
            throw new IllegalStateException("device encoding failed", error);
        }
        return bytes.toByteArray();
    }

    /** The device's own name, or null when the framework will not give one. */
    private static byte[] displayName(BluetoothDevice device) {
        try {
            String name = device.getName();
            return name == null ? null : name.getBytes(java.nio.charset.StandardCharsets.UTF_8);
        } catch (SecurityException denied) {
            return null;
        }
    }

    /**
     * Whether the platform already knows this address, without touching the radio for a new link.
     *
     * `getRemoteDevice` only validates the format, so it cannot answer this: a mistyped address
     * would look known and turn an adoption into a connection attempt. Being in the platform's
     * own device table is the answer, so this reads the same source the inventory does.
     */
    public static boolean knowsAddress(Context context, String address) {
        return deviceRows(context).containsKey(address);
    }

    // ---- bonding -------------------------------------------------------------------------------
    //
    // The platform's bond state is the only receipt, and it arrives as a broadcast. The receiver is
    // registered on the first request and released once nothing is pending, so a process that never
    // pairs holds no extra platform resource.

    /** `BluetoothDevice.BOND_*` for one address, or -1 when the framework cannot say. */
    public static int bondState(Context context, String address) {
        BluetoothAdapter value = adapter(context);
        if (value == null) {
            return -1;
        }
        try {
            return value.getRemoteDevice(address).getBondState();
        } catch (IllegalArgumentException | SecurityException unknown) {
            return -1;
        }
    }

    public static boolean createBond(Context context, String address) {
        BluetoothAdapter value = adapter(context);
        if (value == null) {
            return false;
        }
        try {
            return value.getRemoteDevice(address).createBond();
        } catch (IllegalArgumentException | SecurityException refused) {
            Log.w(TAG, "createBond: " + refused);
            return false;
        }
    }

    @SuppressWarnings("deprecation") // removeBond is hidden on newer platforms only
    public static boolean removeBond(Context context, String address) {
        BluetoothAdapter value = adapter(context);
        if (value == null) {
            return false;
        }
        try {
            BluetoothDevice device = value.getRemoteDevice(address);
            // `BluetoothDevice.removeBond()` is a hidden platform API: the public SDK surface does
            // not declare it, so reflection is the route every Android BLE library takes. A refused
            // invocation answers `false`, which Rust reports as a typed terminal.
            java.lang.reflect.Method method = device.getClass().getMethod("removeBond");
            return Boolean.TRUE.equals(method.invoke(device));
        } catch (ReflectiveOperationException | IllegalArgumentException | SecurityException refused) {
            Log.w(TAG, "removeBond: " + refused);
            return false;
        }
    }

    /** Starts watching bond state; idempotent. False when the registration was refused. */
    public static boolean watchBonds(Context context) {
        if (bondReceiver != null) {
            return true;
        }
        BroadcastReceiver receiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context ignored, Intent intent) {
                if (!BluetoothDevice.ACTION_BOND_STATE_CHANGED.equals(intent.getAction())) {
                    return;
                }
                BluetoothDevice device = intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE);
                int state = intent.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, -1);
                if (device == null || state < 0) {
                    return;
                }
                nativeBondState(device.getAddress(), state);
            }
        };
        IntentFilter filter = new IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                @SuppressWarnings("UnspecifiedRegisterReceiverFlag")
                int flags = Context.RECEIVER_NOT_EXPORTED;
                context.registerReceiver(receiver, filter, flags);
            }
        } catch (RuntimeException refused) {
            Log.w(TAG, "bond receiver registration failed: " + refused);
            return false;
        }
        bondReceiver = receiver;
        return true;
    }

    /** Releases the bond receiver once no request is pending. */
    public static void unwatchBonds(Context context) {
        BroadcastReceiver receiver = bondReceiver;
        bondReceiver = null;
        if (receiver == null) {
            return;
        }
        try {
            context.unregisterReceiver(receiver);
        } catch (IllegalArgumentException unknown) {
            Log.w(TAG, "bond receiver unregister: " + unknown);
        }
    }

    private static BroadcastReceiver bondReceiver;

    private static BluetoothManager bluetoothManager(Context context) {
        return (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
    }

    // ---- discovered topology (pulled by Rust once, after onServicesDiscovered) ----------------

    /**
     * The discovered topology, in the one encoding Rust reads.
     *
     * Pulling this field by field would cross the JNI boundary once per attribute (a UUID, a
     * property mask and an instance id per characteristic), and the framework's own lists are the
     * only place those values live. One blob per discovery keeps the crossing count independent of
     * the peer's table size; the size-prefixed layout is decoded and unit-tested in Rust
     * (`mapper::topology`).
     *
     * Layout, all integers big-endian:
     *
     * <pre>
     * u16 services
     *   u8  primary (1 = primary)
     *   u8  uuidLength, uuid bytes (ASCII)
     *   u16 characteristics
     *     u8  uuidLength, uuid bytes
     *     u16 properties
     *     i32 instance
     *     u16 descriptors
     *       u8 uuidLength, uuid bytes
     * </pre>
     */
    public static byte[] topology(long connection) {
        BluetoothGatt gatt = gatts.get(connection);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        java.io.DataOutputStream out = new java.io.DataOutputStream(bytes);
        try {
            List<BluetoothGattService> discovered = gatt == null ? null : gatt.getServices();
            if (discovered == null) {
                discovered = new ArrayList<>();
            }
            out.writeShort(discovered.size());
            for (BluetoothGattService service : discovered) {
                out.writeByte(
                        service.getType() == BluetoothGattService.SERVICE_TYPE_PRIMARY ? 1 : 0);
                writeUuid(out, service.getUuid());
                List<BluetoothGattCharacteristic> characteristics = service.getCharacteristics();
                out.writeShort(characteristics.size());
                for (BluetoothGattCharacteristic characteristic : characteristics) {
                    writeUuid(out, characteristic.getUuid());
                    out.writeShort(characteristic.getProperties());
                    out.writeInt(characteristic.getInstanceId());
                    List<BluetoothGattDescriptor> descriptors = characteristic.getDescriptors();
                    out.writeShort(descriptors.size());
                    for (BluetoothGattDescriptor descriptor : descriptors) {
                        writeUuid(out, descriptor.getUuid());
                    }
                }
            }
            out.flush();
        } catch (java.io.IOException error) {
            // A ByteArrayOutputStream cannot fail; a broken pipe here would mean the JVM is gone.
            throw new IllegalStateException("topology encoding failed", error);
        }
        return bytes.toByteArray();
    }

    /** One UUID as its canonical ASCII text, length-prefixed; the framework always emits 36. */
    private static void writeUuid(java.io.DataOutputStream out, java.util.UUID uuid)
            throws java.io.IOException {
        byte[] text = uuid.toString().getBytes(java.nio.charset.StandardCharsets.US_ASCII);
        if (text.length > 127) {
            // The encoding carries a one-byte length. Reporting the platform's own value is safer
            // than truncating it into a different UUID, and this is unreachable for a real UUID.
            throw new IllegalStateException("UUID text is longer than the encoding allows");
        }
        out.writeByte(text.length);
        out.write(text);
    }

    /** The index the callback's descriptor has inside its characteristic. */
    private static int descriptorIndex(BluetoothGattDescriptor descriptor) {
        BluetoothGattCharacteristic characteristic = descriptor.getCharacteristic();
        if (characteristic == null) {
            return -1;
        }
        List<BluetoothGattDescriptor> list = characteristic.getDescriptors();
        for (int index = 0; index < list.size(); index++) {
            if (list.get(index) == descriptor) {
                return index;
            }
        }
        return -1;
    }

    /** Finds one characteristic by the instance id Rust was told about. */
    private static BluetoothGattCharacteristic characteristic(BluetoothGatt gatt, int instance) {
        for (BluetoothGattService service : gatt.getServices()) {
            for (BluetoothGattCharacteristic characteristic : service.getCharacteristics()) {
                if (characteristic.getInstanceId() == instance) {
                    return characteristic;
                }
            }
        }
        return null;
    }

    private static final class GattBridge extends BluetoothGattCallback {
        private final long connection;

        GattBridge(long connection) {
            this.connection = connection;
        }

        @Override
        public void onConnectionStateChange(BluetoothGatt gatt, int status, int newState) {
            nativeConnectionState(connection, status, newState);
            if (newState == BluetoothGatt.STATE_DISCONNECTED && !gatts.containsKey(connection)) {
                // Rust already closed this link (or never owned it); the framework object is ours
                // to release, and doing it here keeps a failed connect from leaking a client.
                try {
                    gatt.close();
                } catch (IllegalStateException | SecurityException error) {
                    Log.w(TAG, "close after disconnect: " + error);
                }
            }
        }

        @Override
        public void onServicesDiscovered(BluetoothGatt gatt, int status) {
            nativeServicesDiscovered(connection, status);
        }

        @Override
        @SuppressWarnings("deprecation") // the value-carrying overload needs a newer API level
        public void onCharacteristicRead(
                BluetoothGatt gatt, BluetoothGattCharacteristic characteristic, int status) {
            nativeCharacteristicRead(
                    connection, characteristic.getInstanceId(), status, characteristic.getValue());
        }

        @Override
        public void onCharacteristicRead(
                BluetoothGatt gatt,
                BluetoothGattCharacteristic characteristic,
                byte[] value,
                int status) {
            nativeCharacteristicRead(connection, characteristic.getInstanceId(), status, value);
        }

        @Override
        public void onCharacteristicWrite(
                BluetoothGatt gatt, BluetoothGattCharacteristic characteristic, int status) {
            nativeCharacteristicWrite(connection, characteristic.getInstanceId(), status);
        }

        @Override
        public void onReadRemoteRssi(BluetoothGatt gatt, int rssi, int status) {
            nativeRssi(connection, rssi, status);
        }

        @Override
        public void onMtuChanged(BluetoothGatt gatt, int mtu, int status) {
            nativeMtu(connection, mtu, status);
        }

        @Override
        @SuppressWarnings("deprecation") // the value-carrying overload needs a newer API level
        public void onDescriptorRead(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status) {
            nativeDescriptorRead(
                    connection,
                    descriptor.getCharacteristic().getInstanceId(),
                    descriptorIndex(descriptor),
                    status,
                    descriptor.getValue());
        }

        @Override
        public void onDescriptorRead(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status, byte[] value) {
            nativeDescriptorRead(
                    connection,
                    descriptor.getCharacteristic().getInstanceId(),
                    descriptorIndex(descriptor),
                    status,
                    value);
        }

        @Override
        public void onDescriptorWrite(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status) {
            nativeDescriptorWrite(
                    connection,
                    descriptor.getCharacteristic().getInstanceId(),
                    descriptorIndex(descriptor),
                    status);
        }

        @Override
        @SuppressWarnings("deprecation") // the value-carrying overload needs a newer API level
        public void onCharacteristicChanged(BluetoothGatt gatt, BluetoothGattCharacteristic value) {
            nativeNotification(connection, value.getInstanceId(), value.getValue());
        }

        @Override
        public void onCharacteristicChanged(
                BluetoothGatt gatt, BluetoothGattCharacteristic value, byte[] payload) {
            nativeNotification(connection, value.getInstanceId(), payload);
        }
    }

    private static boolean hasPermission(Context context, String permission) {
        return Build.VERSION.SDK_INT < Build.VERSION_CODES.M
                || context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    private static String scanPermission() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? Manifest.permission.BLUETOOTH_SCAN
                : Manifest.permission.ACCESS_FINE_LOCATION;
    }

    private static String connectPermission() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? Manifest.permission.BLUETOOTH_CONNECT
                : Manifest.permission.BLUETOOTH;
    }
}
