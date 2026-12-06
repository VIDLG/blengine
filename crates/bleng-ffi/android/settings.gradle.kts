pluginManagement {
    repositories {
        val mirror = System.getenv("BLENG_MAVEN_MIRROR")?.trim()?.trimEnd('/')
        if (!mirror.isNullOrEmpty()) {
            maven("$mirror/google")
            maven("$mirror/gradle-plugin")
            maven("$mirror/public")
        }
        google()
        gradlePluginPortal()
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        val mirror = System.getenv("BLENG_MAVEN_MIRROR")?.trim()?.trimEnd('/')
        if (!mirror.isNullOrEmpty()) {
            maven("$mirror/google")
            maven("$mirror/public")
        }
        google()
        mavenCentral()
    }
}

rootProject.name = "bleng-android-package"
include(":bindings")
