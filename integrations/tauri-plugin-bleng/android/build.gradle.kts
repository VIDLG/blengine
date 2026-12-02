import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// The plugin's Android half. The Tauri CLI wires this project into the consuming app from
// `build.rs` (`.android_path("android")`), so an integrator adds the plugin dependency and writes
// no Gradle or Kotlin code of their own.
//
// The shape follows `tauri-cli`'s own plugin template: the same `compileSdk`, and the same Java 8
// bytecode as `:tauri-android` and the app project the CLI generates. A library compiled to a newer
// class-file version than its siblings would silently raise the toolchain floor for every integrator.
plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.blengine.bleng"
    compileSdk = 37

    defaultConfig {
        // `Activity.checkSelfPermission` is API 23; Tauri's own app floor (its default
        // `minSdkVersion`) is 24, so the plugin states that rather than a lower number it never sees.
        minSdk = 24
        // Not optional: `BleHubSeam`'s static methods are found by name from Rust, so R8 removes
        // them from an app that minifies unless this module says otherwise. See the file's comment
        // for the measurement; `tools/tests/test_plugin_minify.py` pins it.
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    // The Java seam is the platform crate's own source, not a copy: one definition, compiled into
    // whichever image links `blehub-android`.
    sourceSets {
        getByName("main") {
            java.srcDir("${projectDir}/../../../platforms/android-rust/java")
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    implementation(project(":tauri-android"))
    // `app.tauri.plugin.Plugin`'s lifecycle hooks are typed with `AppCompatActivity`, and
    // `:tauri-android` carries appcompat only as `implementation`, so it is not on this module's
    // compile classpath. The official plugin template declares the same dependency.
    implementation("androidx.appcompat:appcompat:1.6.0")
    // `ActivityCompat.requestPermissions` — from `core`, not `core-ktx`: this module uses no
    // Kotlin extensions from that artifact.
    implementation("androidx.core:core:1.9.0")
}
