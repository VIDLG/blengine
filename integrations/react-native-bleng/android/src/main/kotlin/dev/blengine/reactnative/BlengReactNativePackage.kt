package dev.blengine.reactnative

import com.facebook.react.BaseReactPackage
import com.facebook.react.bridge.NativeModule
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.module.model.ReactModuleInfo
import com.facebook.react.module.model.ReactModuleInfoProvider
import dev.blengine.reactnative.bridge.NativeBlengBridgeModule

/**
 * RN autolinking entry point for the Android ubrn (JSI) bridge.
 *
 * Android has exactly one native surface: the codegen module [NativeBlengBridgeModule], generated
 * from `specs/NativeBlengBridge.ts`. Both Android and iOS use the unified ubrn JSI bridge.
 *
 * The class lives in `dev.blengine.reactnative`, and RN autolinking discovers the package by
 * scanning sources. `react-native.config.js` names the same package.
 */
class BlengReactNativePackage : BaseReactPackage() {
    override fun getModule(name: String, reactContext: ReactApplicationContext): NativeModule? =
        if (name == NativeBlengBridgeModule.NAME) NativeBlengBridgeModule(reactContext) else null

    override fun getReactModuleInfoProvider(): ReactModuleInfoProvider =
        ReactModuleInfoProvider {
            mapOf(
                NativeBlengBridgeModule.NAME to
                        ReactModuleInfo(
                            NativeBlengBridgeModule.NAME,
                            NativeBlengBridgeModule::class.java.name,
                            false, // canOverrideExistingModule
                            true, // needsEagerInit: available before the first JS call from src/ubrn
                            false, // isCxxModule
                            true, // isTurboModule: TurboModuleManager owns invalidate() delivery
                        )
            )
        }
}
