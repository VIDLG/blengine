package dev.blengine.reactnative.host

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import com.facebook.react.ReactActivity
import com.facebook.react.ReactActivityDelegate
import com.facebook.react.defaults.DefaultReactActivityDelegate

class MainActivity : ReactActivity() {
    override fun getMainComponentName(): String = "BlengHost"

    override fun createReactActivityDelegate(): ReactActivityDelegate =
        DefaultReactActivityDelegate(this, mainComponentName)

    private fun hasBluetoothKeepAlivePermissions(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return true
        }
        return checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) ==
            PackageManager.PERMISSION_GRANTED &&
            checkSelfPermission(Manifest.permission.BLUETOOTH_SCAN) ==
            PackageManager.PERMISSION_GRANTED
    }

    /**
     * The App is leaving the screen: hold the process so an active BLE session is not killed.
     *
     * Scoping the service to the background is the whole point — the user sees the
     * notification only while the App is away, and returning to the App removes it. The
     * service owns no BLE state; it only denies the OS the chance to reclaim the process.
     */
    override fun onStop() {
        if (!isFinishing && !isChangingConfigurations && hasBluetoothKeepAlivePermissions()) {
            try {
                BlengKeepAliveService.start(this)
            } catch (err: RuntimeException) {
                // Android 12+/14+ can reject FGS start when backgrounded without eligibility.
                android.util.Log.w("BlengHost", "KeepAlive foreground service start refused", err)
            }
        }
        super.onStop()
    }

    override fun onStart() {
        super.onStart()
        BlengKeepAliveService.stop(this)
    }
}
