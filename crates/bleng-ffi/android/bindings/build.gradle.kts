plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
    id("maven-publish")
}

android {
    namespace = "dev.blengine.bleng.bindings"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    ndkVersion = "28.2.13676358"

    defaultConfig {
        minSdk = 31
        consumerProguardFiles("consumer-rules.pro")
    }

    sourceSets.getByName("main") {
        java.srcDir("../../../../.work/android-bleng/generated/kotlin")
        // The Rust Android backend's Java seam. The image itself carries the backend
        // (`Central.nativeAndroid`), so the class the seam forwards to must ship with it — a
        // consumer would otherwise compile fine and fail at the first scan with a missing class.
        java.srcDir("../../../../backends/android/java")
        // The central lifetime seam belongs to the image that exports its symbols, not to the
        // backend. It is a second root because the plugin (which links the backend directly) never
        // loads `libbleng_ffi.so` and therefore must not ship the class.
        java.srcDir("../../java")
        jniLibs.srcDir("../../../../.work/android-bleng/generated/jni")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    publishing {
        singleVariant("release")
    }
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    api("net.java.dev.jna:jna:5.18.1@aar")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.10.2")
    implementation("androidx.annotation:annotation:1.9.1")
}

publishing {
    publications {
        register<MavenPublication>("release") {
            groupId = "dev.blengine"
            artifactId = "bleng"
            version = file("../../../../VERSION").readText().trim()
            afterEvaluate {
                from(components["release"])
            }
        }
    }
    repositories {
        maven {
            name = "bleng"
            url = uri(file("../../../../.work/staged/android-bleng-maven"))
        }
    }
}
