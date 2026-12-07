package dev.blengine.flutter.flutter_bleng_host

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            "dev.blengine.flutter_host/scene_dir",
        ).setMethodCallHandler { call, result ->
            if (call.method == "getSceneDir") {
                result.success(applicationContext.applicationInfo.dataDir)
            } else {
                result.notImplemented()
            }
        }
    }
}
