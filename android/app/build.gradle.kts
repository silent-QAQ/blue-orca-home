import org.gradle.api.tasks.testing.Test

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val workspace = rootDir.parentFile
val abis = listOf("arm64-v8a", "x86_64", "x86")
val api = 26
val generated = layout.buildDirectory.dir("generated/ffi")
val nativeDir = generated.map { it.dir("jniLibs") }
val bindingsDir = generated.map { it.dir("kotlin") }
val cargoTarget = workspace.resolve("target")
val ndkRevision = "28.2.13676358"
val localNdk = cargoTarget.resolve("android-ndk-r28c")
val townPreview = providers.gradleProperty("orcaTownPreview").map { it.toBooleanStrict() }.orElse(false).get()

android {
    namespace = "com.blueorca.home"
    compileSdk = 36
    ndkVersion = ndkRevision
    if (System.getenv("ANDROID_NDK_HOME") != null || localNdk.isDirectory) {
        ndkPath = System.getenv("ANDROID_NDK_HOME") ?: localNdk.absolutePath
    }
    defaultConfig {
        applicationId = "com.blueorca.home"
        minSdk = api
        targetSdk = 36
        testInstrumentationRunner = "com.blueorca.home.BrowserSmoke"
        versionCode = providers.gradleProperty("orcaVersionCode").orElse("32").get().toInt().also {
            require(it in 3..2_100_000_000) { "orcaVersionCode 必须高于已有的 v2 安装包" }
        }
        versionName = providers.gradleProperty("orcaVersionName").orElse("0.2.0-beta.11").get()
        ndk { abiFilters += abis }
    }
    packaging.jniLibs.useLegacyPackaging = true
    androidResources { noCompress += listOf("wav") }
    buildFeatures { compose = true; buildConfig = true }
    if (townPreview) buildTypes.getByName("debug") {
        applicationIdSuffix = ".townpreview"
        versionNameSuffix = "-town-preview"
    }
    val releaseStorePath = System.getenv("ORCA_KEYSTORE_PATH")
    if (!releaseStorePath.isNullOrBlank()) {
        signingConfigs.create("stableRelease") {
            storeFile = file(releaseStorePath)
            storePassword = System.getenv("ORCA_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("ORCA_KEY_ALIAS")
            keyPassword = System.getenv("ORCA_KEY_PASSWORD")
        }
        buildTypes.getByName("release").signingConfig = signingConfigs.getByName("stableRelease")
    }
    sourceSets.getByName("main") {
        kotlin.directories.add(bindingsDir.get().asFile.path)
        jniLibs.directories.add(layout.buildDirectory.dir("generated/python").get().asFile.path)
        jniLibs.directories.add(nativeDir.get().asFile.path)
        jniLibs.directories.add(layout.buildDirectory.dir("generated/live2d").get().asFile.path)
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

val bridgeAssets = tasks.register<Sync>("bridgeAssets") {
    from(workspace.resolve("crates/town-service")) { include("town_agent.py") }
    from(workspace.resolve("tools")) { include("orca-distro.py", "orca-linux-bridge.py", "orca-dsh.mjs", "orca-bili.py") }
    into(layout.buildDirectory.dir("generated/bridgeAssets"))
}
android.sourceSets.getByName("main").assets.directories.add(layout.buildDirectory.dir("generated/bridgeAssets").get().asFile.path)

val sdk = androidComponents.sdkComponents.sdkDirectory
val rustLibraries = tasks.register<Exec>("rustLibraries") {
    workingDir(workspace)
    // On Windows, isolate Clang's frontend when compiling the SQLite amalgamation.
    if (System.getProperty("os.name").startsWith("Windows")) {
        environment("TARGET_CFLAGS", System.getenv("TARGET_CFLAGS") ?: "-Os -fno-integrated-cc1")
        environment("TEMP", cargoTarget.absolutePath)
        environment("TMP", cargoTarget.absolutePath)
        doFirst { cargoTarget.mkdirs() }
    }
    // rustup target add aarch64-linux-android x86_64-linux-android i686-linux-android
    // cargo install cargo-ndk --version 4.1.2 --locked --root target/tools
    environment("PATH", cargoTarget.resolve("tools/bin").path + File.pathSeparator + System.getenv("PATH"))
    environment("ANDROID_NDK_HOME", android.ndkPath ?: sdk.get().dir("ndk/$ndkRevision").asFile.path)
    environment("CARGO_TARGET_DIR", cargoTarget)
    commandLine(listOf("cargo", "ndk", "-P", api.toString()) + abis.flatMap { listOf("-t", it) } +
        listOf("-o", nativeDir.get().asFile.path, "build", "--locked", "--release", "-p", "bo-ffi", "--lib"))
    outputs.dir(nativeDir)
    // Let Cargo track the compiler, flags, dependency graph and sources.
    outputs.upToDateWhen { false }
}

val generateBindings = tasks.register<Exec>("generateBindings") {
    dependsOn(rustLibraries)
    workingDir(workspace)
    environment("CARGO_TARGET_DIR", cargoTarget)
    commandLine("cargo", "run", "--locked", "-p", "bo-ffi", "--features", "bindgen", "--bin", "uniffi-bindgen",
        "--", "generate", "--library", nativeDir.get().file("arm64-v8a/libbo_core.so").asFile.path,
        // Fail on missing metadata instead of silently compiling yesterday's Kotlin file.
        "--crate", "bo_core", "--config", "crates/bo-ffi/uniffi.toml", "--language", "kotlin", "--no-format", "--metadata-no-deps",
        "--out-dir", bindingsDir.get().asFile.path)
    outputs.dir(bindingsDir)
    outputs.upToDateWhen { false }
}

// One C translation unit; use the same NDK as cargo-ndk, without a separate CMake installation.
val live2dLibraries = abis.map { abi ->
    tasks.register<Exec>("buildLive2d${abi.replace("-", "_")}") {
        val source = file("src/main/cpp")
        val output = layout.buildDirectory.file("generated/live2d/$abi/liborca_live2d.so").get().asFile
        inputs.dir(source)
        inputs.property("ndk", ndkRevision)
        inputs.property("api", api)
        outputs.file(output)
        doFirst {
            val ndk = file(android.ndkPath ?: sdk.get().dir("ndk/$ndkRevision").asFile.path)
            val host = ndk.resolve("toolchains/llvm/prebuilt").listFiles()!!.single { it.isDirectory }
            val clang = host.resolve(if (host.name.startsWith("windows")) "bin/clang.exe" else "bin/clang")
            val target = when (abi) {
                "arm64-v8a" -> "aarch64"
                "x86" -> "i686"
                else -> abi
            }
            output.parentFile.mkdirs()
            commandLine(clang, "--target=$target-linux-android$api", "-std=c11", "-O2", "-fPIC",
                "-shared", "-fvisibility=hidden", "-Wl,-z,max-page-size=16384", "-Wl,--no-undefined",
                source.resolve("live2d.c"), "-lGLESv2", "-lm", "-o", output)
        }
    }
}

val pythonLibraries = tasks.register<Exec>("pythonLibraries") {
    workingDir(workspace)
    val out = layout.buildDirectory.dir("generated/python").get().asFile
    val ndk = android.ndkPath ?: sdk.get().dir("ndk/$ndkRevision").asFile.path
    inputs.files(workspace.resolve("tools/proot-pins.json"), workspace.resolve("tools/android_python.py"), file("src/main/cpp/python_main.c"))
    inputs.property("ndk", ndkRevision)
    outputs.dir(out)
    commandLine("python", "tools/android_python.py", ndk, out)
}

tasks.named("preBuild") { dependsOn(pythonLibraries, generateBindings, live2dLibraries, bridgeAssets) }

val buildHost = tasks.register<Exec>("buildHost") {
    workingDir(workspace)
    environment("CARGO_TARGET_DIR", cargoTarget)
    commandLine("cargo", "build", "--locked", "-p", "bo-ffi", "-p", "bo-cli")
}

tasks.withType<Test>().configureEach {
    dependsOn(buildHost)
    val host = cargoTarget.resolve("debug")
    val exe = if (System.getProperty("os.name").startsWith("Windows")) "orca.exe" else "orca"
    inputs.files(host.resolve(exe), host.resolve(System.mapLibraryName("bo_core")))
    systemProperty("jna.library.path", host.absolutePath)
    systemProperty("orca.cli", host.resolve(exe).absolutePath)
}

dependencies {
    // Google Maven: AndroidX / Compose (Apache-2.0).
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.core:core-ktx")
    implementation("com.microsoft.onnxruntime:onnxruntime-android:1.22.0")
    implementation("androidx.webkit:webkit:1.12.1")
    implementation(platform("androidx.compose:compose-bom:2025.05.01"))
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    // Termux terminal UI and PTY emulator (Apache-2.0 exception; see NOTICE).
    implementation(project(":terminal-view"))
    implementation(project(":terminal-emulator"))
    // Maven Central: JNA (Apache-2.0 OR LGPL-2.1-or-later); JUnit 4 (EPL-1.0).
    implementation("net.java.dev.jna:jna:5.18.1@aar")
    testRuntimeOnly("net.java.dev.jna:jna:5.18.1@jar")
    // Offline speech recognition (Apache-2.0). Use the same JNA as UniFFI.
    implementation("com.alphacephei:vosk-android:0.3.75@aar")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20230618")
}
