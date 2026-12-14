package android.bluetooth;

public final class BluetoothGatt {
    private final RuntimeException refusal;
    public int disconnects;
    public int closes;

    public BluetoothGatt(RuntimeException refusal) {
        this.refusal = refusal;
    }

    public void disconnect() {
        disconnects++;
        if (refusal != null) {
            throw refusal;
        }
    }

    public void close() {
        closes++;
    }
}
