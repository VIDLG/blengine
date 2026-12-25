// The platform-bound half of companion presence: the system may instantiate this service, in this
// process, whenever an association asks to observe presence — including while the app is otherwise
// not running. It does one thing: translate one platform presence callback into one address,
// label and present fact for the Rust backend, which owns identity, the key and the event lane.
//
// The service declares no permission of its own. The host app declares
// `REQUEST_OBSERVE_COMPANION_DEVICE_PRESENCE` when it opts in with `notifyOnDeviceNearby`, and the
// manifest's `BIND_COMPANION_DEVICE_SERVICE` means only the system can bind this service.
//
// API 31-32 deliver only `onDeviceAppeared(String)`/`onDeviceDisappeared(String)` with the bare
// address; API 33-35 deliver `onDeviceAppeared`/`onDeviceDisappeared` with an `AssociationInfo`
// (whose default implementation is what forwards to the string overloads, so overriding it means
// the string overloads are never reached there); API 36 may deliver `onDevicePresenceEvent`, which
// carries only an association id, so that path resolves the address from this app's own
// associations before publishing.

package dev.blengine.bleng.rust;

import android.annotation.SuppressLint;
import android.companion.AssociationInfo;
import android.companion.CompanionDeviceManager;
import android.companion.DevicePresenceEvent;
import android.os.Build;
import android.util.Log;

import androidx.annotation.RequiresApi;

import java.util.List;
import java.util.Locale;

/**
 * Receives the platform's companion-device presence and forwards it to the Rust backend.
 *
 * <p>Nothing here decides what a transition means: the address is normalized only because the
 * framework's scan results are upper-case and `AssociationInfo` may not be, and the presence flag
 * is the platform's own. The backend allocates the owner-scoped key, so presence and scanning
 * address the same peer with the same key.
 */
@RequiresApi(Build.VERSION_CODES.S)
public final class CompanionDeviceService extends android.companion.CompanionDeviceService {
    private static final String TAG = "BlengCompanionService";

    /**
     * The image the seam forwards to, when this service is bound before the app has loaded it.
     *
     * In the RN image the library is `bleng_ffi`; a host that links the backend directly (the
     * Tauri plugin) has already loaded its own library by the time a ready backend exists, and has
     * no such library to load here. A failure is expected there and harmless.
     */
    static {
        try {
            System.loadLibrary("bleng_ffi");
        } catch (UnsatisfiedLinkError absent) {
            Log.d(TAG, "bleng_ffi is not a separate library in this host");
        }
    }

    /**
     * API 31-32: the only presence callback, carrying the bare address and no label. On API 33+
     * the {@link AssociationInfo} overload below is what the system calls, and because it does not
     * call {@code super} this one is never reached there — one fact, one publication.
     */
    @Deprecated
    @Override
    public void onDeviceAppeared(String address) {
        publish(address, null, true);
    }

    /** API 31-32 counterpart of {@link #onDeviceAppeared(String)}. */
    @Deprecated
    @Override
    public void onDeviceDisappeared(String address) {
        publish(address, null, false);
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    @SuppressWarnings("deprecation") // API 33-35 deliver these; API 36 delivers the event below
    @Override
    public void onDeviceAppeared(AssociationInfo associationInfo) {
        publish(associationInfo, true);
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    @SuppressWarnings("deprecation")
    @Override
    public void onDeviceDisappeared(AssociationInfo associationInfo) {
        publish(associationInfo, false);
    }

    /** API 36 (flag-gated): the event carries only an association id, resolved from our own. */
    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    @SuppressLint({"NewApi", "UnflaggedApi"})
    @Override
    public void onDevicePresenceEvent(DevicePresenceEvent event) {
        if (event == null) {
            return;
        }
        boolean present;
        switch (event.getEvent()) {
            case DevicePresenceEvent.EVENT_BLE_APPEARED:
            case DevicePresenceEvent.EVENT_BT_CONNECTED:
                present = true;
                break;
            case DevicePresenceEvent.EVENT_BLE_DISAPPEARED:
            case DevicePresenceEvent.EVENT_BT_DISCONNECTED:
                present = false;
                break;
            default:
                return;
        }
        AssociationInfo association = resolve(event.getAssociationId());
        if (association != null) {
            publish(association, present);
        }
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private void publish(AssociationInfo association, boolean present) {
        if (association == null || association.getDeviceMacAddress() == null) {
            return;
        }
        CharSequence label = association.getDisplayName();
        publish(
                association.getDeviceMacAddress().toString(),
                label == null ? null : label.toString(),
                present);
    }

    private static void publish(String rawAddress, String localName, boolean present) {
        String address = normalizedAddress(rawAddress);
        if (address == null) {
            return;
        }
        try {
            BlengSeam.publishCompanionPresence(address, localName, present);
        } catch (UnsatisfiedLinkError missing) {
            // The system can bind this service before a ready backend exists. Dropping the fact is
            // the only honest answer: there is nothing to deliver it to, and replaying it later
            // would invent presence the backend never observed.
            Log.w(TAG, "presence dropped: the Rust image is not loaded", missing);
        }
    }

    /** The association this event names, or null when it is not one of this app's own. */
    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    @SuppressLint({"MissingPermission", "NewApi"})
    private AssociationInfo resolve(int associationId) {
        if (associationId == DevicePresenceEvent.NO_ASSOCIATION) {
            return null;
        }
        CompanionDeviceManager manager = getSystemService(CompanionDeviceManager.class);
        if (manager == null) {
            return null;
        }
        try {
            List<AssociationInfo> associations = manager.getMyAssociations();
            if (associations == null) {
                return null;
            }
            for (AssociationInfo association : associations) {
                if (association != null && association.getId() == associationId) {
                    return association;
                }
            }
        } catch (RuntimeException unavailable) {
            Log.w(TAG, "resolve association failed: " + unavailable);
        }
        return null;
    }

    /** The address the rest of the seam knows this peer by; null when the platform will not say. */
    private static String normalizedAddress(String raw) {
        if (raw == null) {
            return null;
        }
        String address = raw.trim().toUpperCase(Locale.ROOT);
        return address.isEmpty() ? null : address;
    }
}
