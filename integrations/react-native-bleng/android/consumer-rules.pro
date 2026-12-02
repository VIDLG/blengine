# Keep generated UniFFI entry points and the Android session adapter reachable by native hosts.
-keep class dev.bleng.** { *; }
-keep class dev.blehub.** { *; }
-keep class dev.blengine.reactnative.bleng.** { *; }
# Nitro creates these hybrid objects from JNI by class name
# (`NitroModulesProxy.createHybridObject("HybridBlengCentral")`), and `react-native-nitro-modules`
# ships no consumer rules of its own. Measured on a minified release build of the formal host
# without this line: `ClassNotFoundException … com.margelo.nitro.blengreactnative.HybridBlengCentral`
# on the first session.
-keep class com.margelo.nitro.blengreactnative.** { *; }
