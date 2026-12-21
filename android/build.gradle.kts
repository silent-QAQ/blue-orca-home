// Google Maven: Android Gradle Plugin; Maven Central: Kotlin Compose plugin (Apache-2.0).
import com.android.build.api.dsl.LibraryExtension
import java.io.File

plugins {
    id("com.android.application") version "9.2.1" apply false
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.10" apply false
}

// The selected Termux libraries are explicitly exempted as Apache-2.0 in
// termux-app-master/LICENSE.md. They need the host SDK values when built here.
allprojects {
    extensions.extraProperties["compileSdkVersion"] = 36
    extensions.extraProperties["minSdkVersion"] = 26
    extensions.extraProperties["targetSdkVersion"] = 36
    extensions.extraProperties["ndkVersion"] = "28.2.13676358"
}

subprojects {
    plugins.withId("com.android.library") {
        extensions.configure<LibraryExtension> {
            val localNdk = rootProject.rootDir.parentFile.resolve("target/android-ndk-r28c")
            if (localNdk.isDirectory) ndkPath = localNdk.absolutePath
        }
    }
}
