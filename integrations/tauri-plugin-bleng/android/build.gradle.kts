import java.io.File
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

fun intProperty(name: String, defaultValue: Int): Int {
    val raw = findProperty(name) ?: return defaultValue
    return raw.toString().trim().toIntOrNull()
        ?: throw GradleException("Gradle property '$name' must be an integer, got: $raw")
}

// Resolve the Java seam (`BlengSeam.java` + `CompanionDeviceService.java`) compiled with Java 8
// bytecode into this library:
// 1. Explicit Gradle property `-PblengAndroidJavaDir=<path>` (or env `BLENG_ANDROID_JAVA_DIR`)
// 2. Packaged/vendored Java sources already present under `android/src/main/java`
// 3. In-repo source directory (`backends/android/java`) when built inside the BLEngine workspace
//
// Never fall back to the React Native/UniFFI `dev.blengine:bleng` AAR: that artifact ships
// `libbleng_ffi.so`, JNA, `CentralLifetime`, and Java 17 bytecode, none of which belong in a Tauri
// app that links `bleng-backend-android` directly.
val seamRelativePath = "dev/blengine/bleng/rust/BlengSeam.java"
val configuredJavaDir =
    findProperty("blengAndroidJavaDir")?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        ?: System.getenv("BLENG_ANDROID_JAVA_DIR")?.trim()?.takeIf { it.isNotEmpty() }
val packagedSeamFile = file("${projectDir}/src/main/java/$seamRelativePath")
val monorepoJavaDir = file("${projectDir}/../../../backends/android/java")
val extraSeamJavaDir: File? =
    when {
        configuredJavaDir != null -> {
            val dir = file(configuredJavaDir)
            if (!dir.isDirectory) {
                throw GradleException(
                    "Configured blengAndroidJavaDir / BLENG_ANDROID_JAVA_DIR is not an existing directory: $dir",
                )
            }
            if (!File(dir, seamRelativePath).isFile) {
                throw GradleException(
                    "Configured blengAndroidJavaDir / BLENG_ANDROID_JAVA_DIR does not contain $seamRelativePath: $dir",
                )
            }
            dir
        }
        packagedSeamFile.isFile -> null
        monorepoJavaDir.isDirectory && File(monorepoJavaDir, seamRelativePath).isFile ->
            monorepoJavaDir
        else ->
            throw GradleException(
                "Could not locate BLEngine's Android Java seam ($seamRelativePath). " +
                    "When building tauri-plugin-bleng outside the BLEngine workspace without vendored Java sources in src/main/java, " +
                    "pass -PblengAndroidJavaDir=<path-to-backends/android/java> (or set BLENG_ANDROID_JAVA_DIR). " +
                    "Do not substitute the React Native/UniFFI dev.blengine:bleng AAR, which bundles libbleng_ffi.so and Java 17 bytecode.",
            )
    }

val resolvedCompileSdk = intProperty("blengCompileSdk", 36)
val resolvedMinSdk = intProperty("blengMinSdk", 31)
if (resolvedMinSdk < 31) {
    throw GradleException(
        "Gradle property 'blengMinSdk' must be >= 31 (BLUETOOTH_SCAN/BLUETOOTH_CONNECT permission floor), got: $resolvedMinSdk",
    )
}

android {
    namespace = "dev.blengine.bleng"
    compileSdk = resolvedCompileSdk

    defaultConfig {
        // API 31 (Android 12) is where `BLUETOOTH_SCAN`/`BLUETOOTH_CONNECT` become the runtime gate
        // together with `neverForLocation`, and no later release changed the BLE permission model.
        minSdk = 31
        if (resolvedMinSdk > 31) {
            minSdk = resolvedMinSdk
        }
        // Not optional: `BlengSeam`'s static methods are found by name from Rust, so R8 removes
        // them from an app that minifies unless this module says otherwise.
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    if (extraSeamJavaDir != null) {
        // One definition of `BlengSeam.java`, compiled into whichever image links `bleng-backend-android`.
        sourceSets {
            getByName("main") {
                java.srcDir(extraSeamJavaDir)
            }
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
}
