import android.bluetooth.BluetoothGatt;
import android.content.Context;
import dev.blengine.bleng.rust.BlengSeam;
import java.io.File;
import java.lang.reflect.Field;
import java.util.Map;

/** Host JVM only. Exercise the compiled seam, including best-effort close after refusal. */
public final class DisconnectProbe {
    private static native boolean run();

    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        System.load(new File(args[0]).getAbsolutePath());
        BlengSeam.initialize(new Context());
        Field field = BlengSeam.class.getDeclaredField("gatts");
        field.setAccessible(true);
        Map<Long, BluetoothGatt> clients = (Map<Long, BluetoothGatt>) field.get(null);
        BluetoothGatt denied = new BluetoothGatt(new SecurityException());
        BluetoothGatt invalid = new BluetoothGatt(new IllegalStateException());
        BluetoothGatt accepted = new BluetoothGatt(null);
        clients.put(1L, denied);
        clients.put(2L, invalid);
        clients.put(4L, accepted);
        if (!run() || !clients.isEmpty()) {
            throw new AssertionError("disconnect dispatch or cleanup failed");
        }
        for (BluetoothGatt client : new BluetoothGatt[] {denied, invalid, accepted}) {
            if (client.disconnects != 2 || client.closes != 1) {
                throw new AssertionError("expected one submission and one cleanup");
            }
        }
        System.out.println("PASS disconnect JNI: permission, invalid state, missing, accepted, cleanup");
    }
}
