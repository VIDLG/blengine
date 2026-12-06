# The codegen spec and the JNI entry points are looked up by name from generated C++ (GetMethodID /
# JNI symbols), so R8 sees no Java caller. The image's own rules travel with `dev.blengine:bleng`.
-keep class dev.blengine.reactnative.bridge.** { *; }
