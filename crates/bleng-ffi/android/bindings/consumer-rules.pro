# JNI resolves BlengSeam and CentralLifetime by name, including static methods called only
# from Rust. Android binds CompanionDeviceService through the merged manifest.
-keep class dev.blengine.bleng.rust.** { *; }
