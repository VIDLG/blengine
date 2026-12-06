// The Java half of the Rust Android backend (`backends/android`).
//
// Android exposes BLE only through these framework classes, so the seam is not removable — but it
// is mechanical on purpose: it forwards `ScanCallback`/`BluetoothGattCallback` results to Rust and
// performs the one framework call Rust asks for. Identity, filtering, event shaping, failure
// classification and the per-link operation queue all live in Rust; nothing here decides what a
// result means or when to try again.
//
// One backend per process: the scanner, the callback and the connection table are static because
// the radio is.

package dev.blengine.bleng.rust;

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
import android.bluetooth.BluetoothStatusCodes;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanFilter;
import android.bluetooth.le.ScanRecord;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.companion.AssociationInfo;
import android.companion.CompanionDeviceManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.ParcelUuid;
import android.util.Log;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;

public final class BlengSeam {
    private static final String TAG = "BlengSeam";
    /** `BluetoothAdapter.STATE_UNKNOWN`; the framework's own answer when it cannot say. */
    private static final int STATE_UNKNOWN = 0;
    /** Not a framework constant: this device has no Bluetooth adapter at all. */
    private static final int NO_ADAPTER = -1;
    /** `adapterSnapshot` flags: the two runtime authorizations and whether a name follows. */
    private static final int FLAG_SCAN_GRANTED = 1;
    private static final int FLAG_CONNECT_GRANTED = 2;
    private static final int FLAG_NAME_PRESENT = 4;
    /**
     * `advertisement` flags: bit0 signals whether the platform reported a connectable boolean,
     * bit1 carries its value so `Some(false)` is distinct from `None`.
     */
    private static final int FLAG_CONNECTABLE_KNOWN = 1;
    private static final int FLAG_CONNECTABLE = 2;

    private static final Object SCAN_LOCK = new Object();
    private static BluetoothLeScanner scanner;
    private static ScanCallback callback;

    private static final Object BOND_LOCK = new Object();
    private static BroadcastReceiver bondReceiver;
    /** Pending programmatic pairing PINs keyed by normalized peer MAC address. */
    private static final Map<String, byte[]> pendingPins = new ConcurrentHashMap<>();

    private static final Object ADAPTER_LOCK = new Object();
    private static BroadcastReceiver adapterReceiver;

    /** Includes pending connects. Rust allocates a process-unique key for each framework client. */
    private static final Map<Long, BluetoothGatt> gatts = new ConcurrentHashMap<>();
    /** Per-connection callback bridges, registered before `connectGatt` so fast callbacks attach safely. */
    private static final Map<Long, GattBridge> bridges = new ConcurrentHashMap<>();
    /** Per-connection characteristic instance-id cache, populated on discovery and cleared on close. */
    private static final Map<Long, Map<Integer, BluetoothGattCharacteristic>> characteristicCache =
            new ConcurrentHashMap<>();
    /** Guarding generation per connection so stale `topology()` snapshots never overwrite a refresh/Service Changed invalidation. */
    private static final Object TOPOLOGY_CACHE_LOCK = new Object();
    private static final Map<Long, AtomicLong> topologyGenerations = new ConcurrentHashMap<>();
    /** The reflection handle for the hidden `refresh()`; resolved on first use. */
    private static volatile java.lang.reflect.Method gattRefreshMethod;

    // ---- blob encoding ------------------------------------------------------------------------

    private interface BlobWriter {
        void write(java.io.DataOutputStream out) throws java.io.IOException;
    }

    private static byte[] blob(String label, BlobWriter body) {
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        java.io.DataOutputStream out = new java.io.DataOutputStream(bytes);
        try {
            body.write(out);
            out.flush();
        } catch (java.io.IOException error) {
            throw new IllegalStateException(label + " encoding failed", error);
        }
        return bytes.toByteArray();
    }

    private BlengSeam() {}

    /** Retains the app's context for every later framework call. Idempotent in Rust. */
    public static native void initialize(Context context);

    // ---- callbacks (Java -> Rust) -------------------------------------------------------------

    private static native void nativeScanResult(byte[] advertisement);

    private static native void nativeScanFailed(int errorCode);

    private static native void nativeConnectionState(long connection, int status, int newState);

    private static native void nativeServicesDiscovered(long client, int status, byte[] topology);

    private static native void nativeServiceChanged(long client);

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

    private static native void nativeAdapterStateChanged(byte[] snapshot);

    private static native void nativeCompanionPresence(
            String address, String localName, boolean present);

    public static void publishCompanionPresence(
            String address, String localName, boolean present) {
        nativeCompanionPresence(address, localName, present);
    }

    // ---- adapter ------------------------------------------------------------------------------

    private static BluetoothManager bluetoothManager(Context context) {
        return (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
    }

    private static BluetoothAdapter adapter(Context context) {
        BluetoothManager manager = bluetoothManager(context);
        return manager == null ? null : manager.getAdapter();
    }

    public static byte[] adapterSnapshot(Context context) {
        BluetoothAdapter adapter = adapter(context);
        int state = NO_ADAPTER;
        byte[] name = null;
        if (adapter != null) {
            try {
                state = adapter.getState();
            } catch (SecurityException denied) {
                state = STATE_UNKNOWN;
            }
            try {
                String text = adapter.getName();
                if (text != null) {
                    name = text.getBytes(java.nio.charset.StandardCharsets.UTF_8);
                }
            } catch (SecurityException denied) {
                // Optional name; authorization bits report permission state.
            }
        }
        int flags = 0;
        if (hasPermission(context, Manifest.permission.BLUETOOTH_SCAN)) {
            flags |= FLAG_SCAN_GRANTED;
        }
        if (hasPermission(context, Manifest.permission.BLUETOOTH_CONNECT)) {
            flags |= FLAG_CONNECT_GRANTED;
        }
        if (name != null) {
            flags |= FLAG_NAME_PRESENT;
        }
        final int adapterState = state;
        final int adapterFlags = flags;
        final byte[] adapterName = name;
        return blob("adapter", out -> {
            out.writeInt(adapterState);
            out.writeByte(adapterFlags);
            out.writeShort(adapterName == null ? 0 : adapterName.length);
            if (adapterName != null) {
                out.write(adapterName, 0, adapterName.length);
            }
        });
    }

    // ---- scan ---------------------------------------------------------------------------------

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
                filters.add(
                        new ScanFilter.Builder().setServiceUuid(ParcelUuid.fromString(uuid)).build());
            }
        }
        ScanSettings.Builder settings =
                new ScanSettings.Builder()
                        .setScanMode(
                                scanMode == Integer.MIN_VALUE
                                        ? ScanSettings.SCAN_MODE_LOW_LATENCY
                                        : scanMode)
                        .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES);
        if (reportDelayMs > 0) {
            settings.setReportDelay(reportDelayMs);
        }
        if (phy >= 0) {
            settings.setPhy(phy);
        }
        if (legacy >= 0) {
            settings.setLegacy(legacy == 1);
        }
        ScanCallback forwarding = new ForwardingCallback();
        synchronized (SCAN_LOCK) {
            scanner = started;
            callback = forwarding;
            try {
                started.startScan(filters.isEmpty() ? null : filters, settings.build(), forwarding);
            } catch (RuntimeException error) {
                if (callback == forwarding) {
                    scanner = null;
                    callback = null;
                }
                throw error;
            }
        }
    }

    /** Stops the scan this class started; a second call is a no-op. */
    public static void stopScan() {
        BluetoothLeScanner stopped;
        ScanCallback forwarding;
        synchronized (SCAN_LOCK) {
            stopped = scanner;
            forwarding = callback;
            scanner = null;
            callback = null;
        }
        if (stopped == null || forwarding == null) {
            return;
        }
        try {
            stopped.stopScan(forwarding);
        } catch (IllegalStateException | SecurityException error) {
            Log.w(TAG, "stopScan: " + error);
        }
    }

    private static byte[] advertisementBytes(ScanResult result) {
        BluetoothDevice device = result.getDevice();
        ScanRecord record = result.getScanRecord();
        byte[] address = device.getAddress().getBytes(java.nio.charset.StandardCharsets.US_ASCII);
        byte[] name =
                record == null || record.getDeviceName() == null
                        ? null
                        : record.getDeviceName()
                                .getBytes(java.nio.charset.StandardCharsets.UTF_8);
        List<ParcelUuid> services = record == null ? null : record.getServiceUuids();
        byte[] manufacturer = manufacturerEntries(record);
        byte[] serviceData = serviceDataEntries(record);
        final int flags =
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                        ? FLAG_CONNECTABLE_KNOWN | (result.isConnectable() ? FLAG_CONNECTABLE : 0)
                        : 0;
        return blob("advertisement", out -> {
            out.writeByte(address.length);
            out.write(address, 0, address.length);
            if (name == null || name.length >= NO_NAME) {
                out.writeByte(NO_NAME);
            } else {
                out.writeByte(name.length);
                out.write(name, 0, name.length);
            }
            out.writeShort(result.getRssi());
            out.writeByte(flags);
            out.writeShort(services == null ? 0 : services.size());
            if (services != null) {
                for (ParcelUuid service : services) {
                    writeUuid(out, service.getUuid());
                }
            }
            out.writeShort(manufacturer.length);
            out.write(manufacturer, 0, manufacturer.length);
            out.writeShort(serviceData.length);
            out.write(serviceData, 0, serviceData.length);
        });
    }

    private static void forward(ScanResult result) {
        if (result == null || result.getDevice() == null) {
            return;
        }
        nativeScanResult(advertisementBytes(result));
    }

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
                continue;
            }
            out.write(text.length);
            out.write(text, 0, text.length);
            out.write(payload.length);
            out.write(payload, 0, payload.length);
        }
        return out.toByteArray();
    }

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
        private boolean isActive() {
            synchronized (SCAN_LOCK) {
                return callback == this;
            }
        }

        @Override
        public void onScanResult(int callbackType, ScanResult result) {
            if (!isActive()) {
                return;
            }
            forward(result);
        }

        @Override
        public void onBatchScanResults(List<ScanResult> results) {
            if (!isActive()) {
                return;
            }
            for (ScanResult result : results) {
                if (!isActive()) {
                    return;
                }
                forward(result);
            }
        }

        @Override
        public void onScanFailed(int errorCode) {
            boolean active;
            synchronized (SCAN_LOCK) {
                active = callback == this;
                if (active) {
                    scanner = null;
                    callback = null;
                }
            }
            if (!active) {
                return;
            }
            Log.w(TAG, "scan failed: " + errorCode);
            nativeScanFailed(errorCode);
        }
    }

    // ---- connections --------------------------------------------------------------------------

    @SuppressWarnings("deprecation") // the transport overload is the only one below API 33
    public static boolean connectGatt(
            Context context, String address, long connection, boolean autoConnect) {
        BluetoothAdapter adapter = adapter(context);
        if (adapter == null) {
            throw new IllegalStateException("this device has no Bluetooth adapter");
        }
        BluetoothDevice device = adapter.getRemoteDevice(address);
        GattBridge bridge = new GattBridge(connection);
        bridges.put(connection, bridge);
        BluetoothGatt gatt;
        try {
            gatt =
                    device.connectGatt(
                            context,
                            autoConnect,
                            bridge,
                            BluetoothDevice.TRANSPORT_LE);
        } catch (RuntimeException error) {
            bridges.remove(connection, bridge);
            throw error;
        }
        if (gatt == null) {
            bridges.remove(connection, bridge);
            return false;
        }
        bridge.attach(gatt);
        return true;
    }

    /** Drops one link and releases the framework client. */
    public static void closeGatt(long connection) {
        GattBridge bridge = bridges.remove(connection);
        BluetoothGatt gatt;
        if (bridge != null) {
            gatt = bridge.closeAndTakeGatt();
        } else {
            gatt = gatts.remove(connection);
        }
        invalidateTopologyCache(connection, true);
        if (gatt == null) {
            return;
        }
        closeGattHandle(gatt);
    }

    private static void closeGattHandle(BluetoothGatt gatt) {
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

    /** Asks the framework to end one link without releasing the client. */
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
                gatt == null ? null : characteristic(connection, gatt, instance);
        return characteristic != null && gatt.readCharacteristic(characteristic);
    }

    @SuppressWarnings("deprecation") // API < 33 fallback uses setValue + writeCharacteristic(c)
    public static boolean writeCharacteristic(
            long connection, int instance, byte[] value, boolean withoutResponse) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattCharacteristic characteristic =
                gatt == null ? null : characteristic(connection, gatt, instance);
        if (characteristic == null) {
            return false;
        }
        int writeType =
                withoutResponse
                        ? BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                        : BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return gatt.writeCharacteristic(characteristic, value, writeType)
                    == BluetoothStatusCodes.SUCCESS;
        }
        characteristic.setWriteType(writeType);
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

    public static boolean setCharacteristicNotification(
            long connection, int instance, boolean enable) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattCharacteristic characteristic =
                gatt == null ? null : characteristic(connection, gatt, instance);
        return characteristic != null && gatt.setCharacteristicNotification(characteristic, enable);
    }

    // ---- descriptors --------------------------------------------------------------------------

    public static boolean readDescriptor(long connection, int instance, int descriptor) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattDescriptor target =
                gatt == null ? null : descriptor(connection, gatt, instance, descriptor);
        return target != null && gatt.readDescriptor(target);
    }

    @SuppressWarnings("deprecation") // API < 33 fallback uses setValue + writeDescriptor(d)
    public static boolean writeDescriptor(
            long connection, int instance, int descriptor, byte[] value) {
        BluetoothGatt gatt = gatts.get(connection);
        BluetoothGattDescriptor target =
                gatt == null ? null : descriptor(connection, gatt, instance, descriptor);
        if (target == null) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return gatt.writeDescriptor(target, value) == BluetoothStatusCodes.SUCCESS;
        }
        target.setValue(value);
        return gatt.writeDescriptor(target);
    }

    private static BluetoothGattDescriptor descriptor(
            long connection, BluetoothGatt gatt, int instance, int index) {
        BluetoothGattCharacteristic characteristic = characteristic(connection, gatt, instance);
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
            boolean refreshed = Boolean.TRUE.equals(method.invoke(gatt));
            if (refreshed) {
                invalidateTopologyCache(connection, false);
            }
            return refreshed;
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

    // ---- system inventory ----------------------------------------------------------------------

    private static final int FLAG_CONNECTED = 1;
    private static final int FLAG_BONDED = 2;
    private static final int FLAG_COMPANION = 4;
    private static final int NO_NAME = 0xFF;

    private static final class DeviceRow {
        BluetoothDevice device;
        String fallbackName;
        int flags;

        DeviceRow(BluetoothDevice device, String fallbackName) {
            this.device = device;
            this.fallbackName = fallbackName;
        }
    }

    private static java.util.LinkedHashMap<String, DeviceRow> deviceRows(Context context) {
        java.util.LinkedHashMap<String, DeviceRow> rows = new java.util.LinkedHashMap<>();
        BluetoothManager manager = bluetoothManager(context);
        if (manager != null) {
            try {
                List<BluetoothDevice> connected = manager.getConnectedDevices(BluetoothProfile.GATT);
                if (connected != null) {
                    for (BluetoothDevice device : connected) {
                        remember(rows, device, FLAG_CONNECTED);
                    }
                }
            } catch (SecurityException denied) {
                Log.w(TAG, "connected devices: " + denied);
            }
        }
        BluetoothAdapter value = adapter(context);
        if (value != null) {
            try {
                java.util.Set<BluetoothDevice> bonded = value.getBondedDevices();
                if (bonded != null) {
                    for (BluetoothDevice device : bonded) {
                        remember(rows, device, FLAG_BONDED);
                    }
                }
            } catch (SecurityException denied) {
                Log.w(TAG, "bonded devices: " + denied);
            }
        }
        rememberCompanionDevices(context, rows);
        return rows;
    }

    @SuppressWarnings("deprecation")
    private static void rememberCompanionDevices(
            Context context, java.util.Map<String, DeviceRow> rows) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        CompanionDeviceManager companion = context.getSystemService(CompanionDeviceManager.class);
        if (companion == null) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                for (AssociationInfo association : companion.getMyAssociations()) {
                    if (association == null || association.getDeviceMacAddress() == null) {
                        continue;
                    }
                    CharSequence label = association.getDisplayName();
                    rememberCompanion(
                            rows,
                            association.getDeviceMacAddress().toString(),
                            label == null ? null : label.toString());
                }
            } else {
                for (String address : companion.getAssociations()) {
                    rememberCompanion(rows, address, null);
                }
            }
        } catch (RuntimeException unavailable) {
            Log.w(TAG, "companion devices: " + unavailable);
        }
    }

    private static void remember(
            java.util.Map<String, DeviceRow> rows, BluetoothDevice device, int flag) {
        if (device == null) {
            return;
        }
        String address = normalizeAddress(device.getAddress());
        if (address == null) {
            return;
        }
        DeviceRow row = rows.get(address);
        if (row == null) {
            row = new DeviceRow(device, null);
            rows.put(address, row);
        } else if (row.device == null) {
            row.device = device;
        }
        row.flags |= flag;
    }

    private static void rememberCompanion(
            java.util.Map<String, DeviceRow> rows, String rawAddress, String displayName) {
        String address = normalizeAddress(rawAddress);
        if (address == null) {
            return;
        }
        DeviceRow row = rows.get(address);
        if (row == null) {
            row = new DeviceRow(null, displayName);
            rows.put(address, row);
        } else if (row.fallbackName == null && displayName != null) {
            row.fallbackName = displayName;
        }
        row.flags |= FLAG_COMPANION;
    }

    private static String normalizeAddress(String raw) {
        if (raw == null) {
            return null;
        }
        String address = raw.trim().toUpperCase(Locale.ROOT);
        return address.isEmpty() ? null : address;
    }

    public static byte[] deviceRecords(Context context) {
        java.util.LinkedHashMap<String, DeviceRow> rows = deviceRows(context);
        return blob("device", out -> {
            out.writeShort(rows.size());
            for (java.util.Map.Entry<String, DeviceRow> entry : rows.entrySet()) {
                byte[] address =
                        entry.getKey().getBytes(java.nio.charset.StandardCharsets.US_ASCII);
                out.writeByte(address.length);
                out.write(address, 0, address.length);
                byte[] name = displayName(entry.getValue());
                if (name == null || name.length >= NO_NAME) {
                    out.writeByte(NO_NAME);
                } else {
                    out.writeByte(name.length);
                    out.write(name, 0, name.length);
                }
                out.writeByte(entry.getValue().flags);
            }
        });
    }

    private static byte[] displayName(DeviceRow row) {
        if (row.device != null) {
            try {
                String name = row.device.getName();
                if (name != null && !name.isEmpty()) {
                    return name.getBytes(java.nio.charset.StandardCharsets.UTF_8);
                }
            } catch (SecurityException denied) {
                // Fall back to companion association display name if available.
            }
        }
        return row.fallbackName == null
                ? null
                : row.fallbackName.getBytes(java.nio.charset.StandardCharsets.UTF_8);
    }

    public static boolean knowsAddress(Context context, String address) {
        String normalized = normalizeAddress(address);
        return normalized != null && deviceRows(context).containsKey(normalized);
    }

    // ---- bonding -------------------------------------------------------------------------------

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

    private static Context appContext(Context context) {
        Context app = context.getApplicationContext();
        return app != null ? app : context;
    }

    private static void zeroPin(byte[] pin) {
        if (pin != null) {
            Arrays.fill(pin, (byte) 0);
        }
    }

    private static void clearAllPendingPins() {
        for (String key : new ArrayList<>(pendingPins.keySet())) {
            zeroPin(pendingPins.remove(key));
        }
    }

    public static void clearPendingPin(String address) {
        String normalized = normalizeAddress(address);
        if (normalized != null) {
            zeroPin(pendingPins.remove(normalized));
        }
    }

    public static boolean createBond(Context context, String address, byte[] pin) {
        try {
            BluetoothAdapter value = adapter(context);
            if (value == null) {
                return false;
            }
            String normalized = normalizeAddress(address);
            if (pin != null && normalized != null) {
                zeroPin(pendingPins.put(normalized, pin.clone()));
            } else if (normalized != null) {
                zeroPin(pendingPins.remove(normalized));
            }
            try {
                boolean started = value.getRemoteDevice(address).createBond();
                if (!started && normalized != null) {
                    zeroPin(pendingPins.remove(normalized));
                }
                return started;
            } catch (IllegalArgumentException | SecurityException refused) {
                if (normalized != null) {
                    zeroPin(pendingPins.remove(normalized));
                }
                Log.w(TAG, "createBond: " + refused);
                return false;
            }
        } finally {
            zeroPin(pin);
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
            java.lang.reflect.Method method = device.getClass().getMethod("removeBond");
            return Boolean.TRUE.equals(method.invoke(device));
        } catch (ReflectiveOperationException | IllegalArgumentException | SecurityException refused) {
            Log.w(TAG, "removeBond: " + refused);
            return false;
        }
    }

    @SuppressWarnings("UnspecifiedRegisterReceiverFlag") // the two-argument form is the pre-33 API
    public static boolean watchBonds(Context context) {
        synchronized (BOND_LOCK) {
            if (bondReceiver != null) {
                return true;
            }
            BroadcastReceiver receiver = new BroadcastReceiver() {
                @Override
                public void onReceive(Context ignored, Intent intent) {
                    String action = intent.getAction();
                    if (BluetoothDevice.ACTION_PAIRING_REQUEST.equals(action)) {
                        @SuppressWarnings("deprecation")
                        BluetoothDevice device =
                                intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE);
                        int variant = intent.getIntExtra(BluetoothDevice.EXTRA_PAIRING_VARIANT, -1);
                        if (device == null || variant != BluetoothDevice.PAIRING_VARIANT_PIN) {
                            return;
                        }
                        String normalized = normalizeAddress(device.getAddress());
                        byte[] pin = normalized == null ? null : pendingPins.remove(normalized);
                        if (pin == null) {
                            return;
                        }
                        try {
                            if (device.setPin(pin) && isOrderedBroadcast()) {
                                try {
                                    abortBroadcast();
                                } catch (RuntimeException refusedAbort) {
                                    Log.w(TAG, "abortBroadcast: " + refusedAbort);
                                }
                            }
                        } catch (IllegalArgumentException | SecurityException refused) {
                            Log.w(TAG, "setPin: " + refused);
                        } finally {
                            zeroPin(pin);
                        }
                        return;
                    }
                    if (!BluetoothDevice.ACTION_BOND_STATE_CHANGED.equals(action)) {
                        return;
                    }
                    @SuppressWarnings("deprecation")
                    BluetoothDevice device =
                            intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE);
                    int state = intent.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, -1);
                    if (device == null || state < 0) {
                        return;
                    }
                    if (state == BluetoothDevice.BOND_BONDED
                            || state == BluetoothDevice.BOND_NONE) {
                        clearPendingPin(device.getAddress());
                    }
                    nativeBondState(device.getAddress(), state);
                }
            };
            IntentFilter filter = new IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED);
            filter.addAction(BluetoothDevice.ACTION_PAIRING_REQUEST);
            filter.setPriority(IntentFilter.SYSTEM_HIGH_PRIORITY);
            Context app = appContext(context);
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    // `ACTION_BOND_STATE_CHANGED` and `ACTION_PAIRING_REQUEST` are broadcast by
                    // `com.android.bluetooth` (BLUETOOTH_UID 1002, not SYSTEM_UID 1000), which
                    // Android 13+ blocks for `RECEIVER_NOT_EXPORTED` receivers.
                    app.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED);
                } else {
                    app.registerReceiver(receiver, filter);
                }
            } catch (RuntimeException refused) {
                Log.w(TAG, "bond receiver registration failed: " + refused);
                return false;
            }
            bondReceiver = receiver;
            return true;
        }
    }

    public static void unwatchBonds(Context context) {
        BroadcastReceiver receiver;
        synchronized (BOND_LOCK) {
            receiver = bondReceiver;
            bondReceiver = null;
            clearAllPendingPins();
        }
        if (receiver == null) {
            return;
        }
        try {
            appContext(context).unregisterReceiver(receiver);
        } catch (IllegalArgumentException unknown) {
            Log.w(TAG, "bond receiver unregister: " + unknown);
        }
    }

    /** Watches `BluetoothAdapter.ACTION_STATE_CHANGED` and pushes live adapter snapshots to Rust. */
    @SuppressWarnings("UnspecifiedRegisterReceiverFlag") // the two-argument form is the pre-33 API
    public static boolean watchAdapter(Context context) {
        synchronized (ADAPTER_LOCK) {
            if (adapterReceiver != null) {
                return true;
            }
            Context app = appContext(context);
            BroadcastReceiver receiver = new BroadcastReceiver() {
                @Override
                public void onReceive(Context ignored, Intent intent) {
                    if (!BluetoothAdapter.ACTION_STATE_CHANGED.equals(intent.getAction())) {
                        return;
                    }
                    nativeAdapterStateChanged(adapterSnapshot(app));
                }
            };
            IntentFilter filter = new IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED);
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    app.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED);
                } else {
                    app.registerReceiver(receiver, filter);
                }
            } catch (RuntimeException refused) {
                Log.w(TAG, "adapter receiver registration failed: " + refused);
                return false;
            }
            adapterReceiver = receiver;
            return true;
        }
    }

    public static void unwatchAdapter(Context context) {
        BroadcastReceiver receiver;
        synchronized (ADAPTER_LOCK) {
            receiver = adapterReceiver;
            adapterReceiver = null;
        }
        if (receiver == null) {
            return;
        }
        try {
            appContext(context).unregisterReceiver(receiver);
        } catch (IllegalArgumentException unknown) {
            Log.w(TAG, "adapter receiver unregister: " + unknown);
        }
    }

    // ---- discovered topology ------------------------------------------------------------------

    private static void invalidateTopologyCache(long connection, boolean removeGeneration) {
        synchronized (TOPOLOGY_CACHE_LOCK) {
            if (removeGeneration || !gatts.containsKey(connection)) {
                AtomicLong gen = topologyGenerations.remove(connection);
                if (gen != null) {
                    gen.incrementAndGet();
                }
            } else {
                AtomicLong gen =
                        topologyGenerations.computeIfAbsent(connection, k -> new AtomicLong(0L));
                gen.incrementAndGet();
            }
            characteristicCache.remove(connection);
        }
    }

    private static byte[] topology(long connection, BluetoothGatt gatt) {
        long startGen;
        boolean live;
        synchronized (TOPOLOGY_CACHE_LOCK) {
            live = gatts.get(connection) == gatt;
            startGen =
                    live
                            ? topologyGenerations
                                    .computeIfAbsent(connection, k -> new AtomicLong(0L))
                                    .get()
                            : -1L;
        }
        List<BluetoothGattService> services = gatt.getServices();
        Map<Integer, BluetoothGattCharacteristic> cache = new HashMap<>();
        byte[] encoded =
                blob("topology", out -> {
                    out.writeShort(services.size());
                    for (BluetoothGattService service : services) {
                        out.writeByte(
                                service.getType() == BluetoothGattService.SERVICE_TYPE_PRIMARY
                                        ? 1
                                        : 0);
                        writeUuid(out, service.getUuid());
                        List<BluetoothGattCharacteristic> characteristics =
                                service.getCharacteristics();
                        out.writeShort(characteristics.size());
                        for (BluetoothGattCharacteristic characteristic : characteristics) {
                            cache.put(characteristic.getInstanceId(), characteristic);
                            writeUuid(out, characteristic.getUuid());
                            out.writeShort(characteristic.getProperties());
                            out.writeInt(characteristic.getInstanceId());
                            List<BluetoothGattDescriptor> descriptors =
                                    characteristic.getDescriptors();
                            out.writeShort(descriptors.size());
                            for (BluetoothGattDescriptor descriptor : descriptors) {
                                writeUuid(out, descriptor.getUuid());
                            }
                        }
                    }
                });
        if (live) {
            synchronized (TOPOLOGY_CACHE_LOCK) {
                AtomicLong current = topologyGenerations.get(connection);
                if (gatts.get(connection) == gatt
                        && current != null
                        && current.get() == startGen) {
                    characteristicCache.put(connection, cache);
                }
            }
        }
        return encoded;
    }

    private static void writeUuid(java.io.DataOutputStream out, java.util.UUID uuid)
            throws java.io.IOException {
        byte[] text = uuid.toString().getBytes(java.nio.charset.StandardCharsets.US_ASCII);
        if (text.length > 127) {
            throw new IllegalStateException("UUID text is longer than the encoding allows");
        }
        out.writeByte(text.length);
        out.write(text);
    }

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

    private static BluetoothGattCharacteristic characteristic(
            long connection, BluetoothGatt gatt, int instance) {
        Map<Integer, BluetoothGattCharacteristic> cached = characteristicCache.get(connection);
        if (cached != null) {
            BluetoothGattCharacteristic hit = cached.get(instance);
            if (hit != null) {
                return hit;
            }
        }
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
        private boolean closed;

        GattBridge(long connection) {
            this.connection = connection;
        }

        void attach(BluetoothGatt gatt) {
            boolean closeNow;
            synchronized (this) {
                closeNow = closed;
                if (!closeNow) {
                    gatts.putIfAbsent(connection, gatt);
                }
            }
            if (closeNow) {
                closeGattHandle(gatt);
            }
        }

        BluetoothGatt closeAndTakeGatt() {
            synchronized (this) {
                closed = true;
                characteristicCache.remove(connection);
                return gatts.remove(connection);
            }
        }

        @Override
        public void onConnectionStateChange(BluetoothGatt gatt, int status, int newState) {
            attach(gatt);
            nativeConnectionState(connection, status, newState);
        }

        @Override
        public void onServicesDiscovered(BluetoothGatt gatt, int status) {
            byte[] services = null;
            if (status == BluetoothGatt.GATT_SUCCESS) {
                try {
                    services = topology(connection, gatt);
                } catch (RuntimeException error) {
                    Log.w(TAG, "cannot snapshot discovered services", error);
                }
            }
            nativeServicesDiscovered(connection, status, services);
        }

        /**
         * API 31+: the peer's database changed (Service Changed). Everything the last discovery
         * returned is stale, so the instance cache goes too; Rust retires the session and the next
         * discovery repopulates both.
         */
        @Override
        public void onServiceChanged(BluetoothGatt gatt) {
            invalidateTopologyCache(connection, false);
            nativeServiceChanged(connection);
        }

        @Override
        @SuppressWarnings("deprecation") // API < 33 callback overload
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
        @SuppressWarnings("deprecation") // API < 33 callback overload
        public void onDescriptorRead(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status) {
            BluetoothGattCharacteristic parent =
                    descriptor == null ? null : descriptor.getCharacteristic();
            if (parent == null) {
                return;
            }
            nativeDescriptorRead(
                    connection,
                    parent.getInstanceId(),
                    descriptorIndex(descriptor),
                    status,
                    descriptor.getValue());
        }

        @Override
        public void onDescriptorRead(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status, byte[] value) {
            BluetoothGattCharacteristic parent =
                    descriptor == null ? null : descriptor.getCharacteristic();
            if (parent == null) {
                return;
            }
            nativeDescriptorRead(
                    connection,
                    parent.getInstanceId(),
                    descriptorIndex(descriptor),
                    status,
                    value);
        }

        @Override
        public void onDescriptorWrite(
                BluetoothGatt gatt, BluetoothGattDescriptor descriptor, int status) {
            BluetoothGattCharacteristic parent =
                    descriptor == null ? null : descriptor.getCharacteristic();
            if (parent == null) {
                return;
            }
            nativeDescriptorWrite(
                    connection,
                    parent.getInstanceId(),
                    descriptorIndex(descriptor),
                    status);
        }

        @Override
        @SuppressWarnings("deprecation") // API < 33 callback overload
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
        return context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }
}
