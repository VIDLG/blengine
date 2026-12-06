package dev.blengine.reactnative.host

import com.facebook.react.ReactPackage
import com.facebook.react.bridge.NativeModule
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod
import com.facebook.react.uimanager.ViewManager
import java.io.File

/**
 * Minimal file-based IPC bridge strictly inside the test host's own data directory
 * (`applicationInfo.dataDir`), used by `sceneRunner.ts` to read host-pushed scene plans,
 * exchange sequenced handoff markers, and publish run-scoped scene receipts.
 */
class SceneBridgeModule(
  private val reactContext: ReactApplicationContext,
) : ReactContextBaseJavaModule(reactContext) {

  override fun getName(): String = "BlengSceneBridge"

  private fun resolveSafe(relativePath: String): File {
    require(relativePath.isNotEmpty()) { "empty relative path" }
    require(!relativePath.startsWith("/")) { "absolute path refused" }
    val root = File(reactContext.applicationInfo.dataDir).canonicalFile
    val target = File(root, relativePath).canonicalFile
    require(target == root || target.path.startsWith(root.path + File.separator)) {
      "path escapes app data directory"
    }
    return target
  }

  @ReactMethod
  fun readText(relativePath: String, promise: Promise) {
    try {
      val file = resolveSafe(relativePath)
      if (!file.isFile) {
        promise.resolve(null)
        return
      }
      promise.resolve(file.readText(Charsets.UTF_8))
    } catch (err: Throwable) {
      promise.reject("E_READ", err)
    }
  }

  @ReactMethod
  fun writeText(relativePath: String, content: String, promise: Promise) {
    try {
      val target = resolveSafe(relativePath)
      target.parentFile?.mkdirs()
      val tmp = File(target.parentFile, "${target.name}.tmp.${System.nanoTime()}")
      tmp.writeText(content, Charsets.UTF_8)
      if (!tmp.renameTo(target)) {
        tmp.copyTo(target, overwrite = true)
        tmp.delete()
      }
      promise.resolve(null)
    } catch (err: Throwable) {
      promise.reject("E_WRITE", err)
    }
  }

  @ReactMethod
  fun deletePath(relativePath: String, promise: Promise) {
    try {
      val target = resolveSafe(relativePath)
      if (target.exists()) {
        target.deleteRecursively()
      }
      promise.resolve(null)
    } catch (err: Throwable) {
      promise.reject("E_DELETE", err)
    }
  }

  @ReactMethod
  fun exists(relativePath: String, promise: Promise) {
    try {
      val target = resolveSafe(relativePath)
      promise.resolve(target.exists())
    } catch (err: Throwable) {
      promise.reject("E_EXISTS", err)
    }
  }
}

class SceneBridgePackage : ReactPackage {
  override fun createNativeModules(reactContext: ReactApplicationContext): List<NativeModule> =
    listOf(SceneBridgeModule(reactContext))

  override fun createViewManagers(
    reactContext: ReactApplicationContext,
  ): List<ViewManager<*, *>> = emptyList()
}
