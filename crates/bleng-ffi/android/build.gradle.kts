plugins {
    id("com.android.library") version "8.10.1" apply false
}

allprojects {
    layout.buildDirectory.set(rootProject.file("../../../.work/android-bleng/packaging/${project.name}"))
}
