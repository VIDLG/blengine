# Preserve generated JNA interfaces and their native method names under shrinking.
-keep class dev.bleng_core.** { *; }
-keep class dev.bleng_ffi.** { *; }
# The Rust images' Java seams: the backend's `BlengSeam` (`backends/android/java`) and the
# central retention shim `CentralLifetime` (`crates/bleng-ffi/java`). Their static methods are invoked
# from Rust through `GetStaticMethodID` by name, so R8 sees no callers and both removes and renames
# them in a minifying app (measured on the same seam in the Tauri plugin: 26 of 28 public statics
# gone).
-keep class dev.blengine.bleng.rust.** { *; }
# JNA ships a desktop entry point (`Native.getWindowHandle0(java.awt.Component)`) that Android never
# has. Without this, R8 fails the build outright rather than warning.
-dontwarn java.awt.**
# JNA resolves its own fields reflectively (`com.sun.jna.Pointer.peer`, structure layouts) and the
# `jna` AAR ships no rules. Measured on a minified release build of the formal host without these:
# `Can't obtain peer field ID for class com.sun.jna.Pointer` on the first session.
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { *; }
