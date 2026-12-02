# Rules an app inherits when it consumes this plugin.
#
# `BleHubSeam` is the platform crate's Java seam, compiled into this module. Every capability the
# Rust backend performs is one of its static methods, looked up **at run time** with
# `GetStaticMethodID` by name and JNI signature — so from R8's point of view those methods have no
# callers and no references. Measured on a minified release build of `examples/tauri-quickstart`
# (`optimization { enable = true }`): 26 of the seam's 28 public static methods were removed from
# `classes.dex`, leaving only `initialize` — the one method Kotlin actually calls. That is one
# `NoSuchMethodError` per capability on the first request.
#
# The whole class is the contract — it is thin forwarding, and its methods exist to be found by
# name — so this keeps all of it rather than a method whitelist that would silently drift the next
# time a capability is added. `tools/tests/test_plugin_minify.py` pins the rule against the seam's
# source.
-keep class dev.blengine.blehub.rust.BleHubSeam { *; }

# Nothing else needs a rule here, also measured on that build: `BlengPlugin` is kept by
# `:tauri-android`'s own consumer rules (`@TauriPlugin` + `@Command`), and the top-level
# `noteFilesDir` is kept by AGP's default rules for `native` methods. Its field names do get
# renamed (`f`, `d`, …), which is harmless — nothing looks them up.
