import java.io.File
import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

val ndkVer = "28.2.13676358"
val rustDir: File = rootProject.file("../core-rust")
val rustJniDir = layout.buildDirectory.dir("rustJniLibs")
val uniffiDir = layout.buildDirectory.dir("generated/uniffi/kotlin")
val abis: List<String> = (project.findProperty("terralink.abis") as String? ?: "arm64-v8a")
    .split(",").map { it.trim() }.filter { it.isNotEmpty() }

// Release signing key, first match wins:
// 1. CI: TERRALINK_KEYSTORE_FILE + TERRALINK_KEYSTORE_PASSWORD + TERRALINK_KEY_ALIAS + TERRALINK_KEY_PASSWORD;
// 2. android/keystore.properties (git-ignored);
// 3. ~/.terralink-signing/keystore.properties.
// Keys: storeFile, storePassword, keyAlias, keyPassword. Without one, release builds use the debug key.
val releaseKey: Properties? = run {
    val envFile = System.getenv("TERRALINK_KEYSTORE_FILE")
    if (!envFile.isNullOrBlank() && File(envFile).isFile) {
        return@run Properties().apply {
            setProperty("storeFile", envFile)
            setProperty("storePassword", System.getenv("TERRALINK_KEYSTORE_PASSWORD") ?: "")
            setProperty("keyAlias", System.getenv("TERRALINK_KEY_ALIAS") ?: "terralink")
            setProperty("keyPassword", System.getenv("TERRALINK_KEY_PASSWORD") ?: System.getenv("TERRALINK_KEYSTORE_PASSWORD") ?: "")
        }
    }
    listOf(rootProject.file("keystore.properties"), File(System.getProperty("user.home"), ".terralink-signing/keystore.properties"))
        .firstOrNull { it.isFile }
        ?.let { f -> Properties().apply { f.inputStream().use { load(it) } } }
        ?.takeIf { File(it.getProperty("storeFile", "")).isFile }
}

android {
    namespace = "my.rfhn.app.terralink"
    compileSdk = 36
    ndkVersion = ndkVer

    defaultConfig {
        applicationId = "my.rfhn.app.terralink"
        minSdk = 26
        targetSdk = 36
        versionCode = 28
        versionName = "1.1.0"
        // Preview builds can pretend to be older to exercise the in-app updater:
        // ./gradlew assembleRelease -Pterralink.versionName=0.4.2 -Pterralink.versionCode=6
        (project.findProperty("terralink.versionCode") as String?)?.toIntOrNull()?.let { versionCode = it }
        (project.findProperty("terralink.versionName") as String?)?.let { versionName = it }
        externalNativeBuild {
            cmake { arguments += listOf("-DANDROID_STL=c++_static") }
        }
    }

    signingConfigs {
        if (releaseKey != null) {
            create("release") {
                storeFile = File(releaseKey.getProperty("storeFile"))
                storePassword = releaseKey.getProperty("storePassword")
                keyAlias = releaseKey.getProperty("keyAlias")
                keyPassword = releaseKey.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Debug key only when no release key is configured (e.g. forks without the CI secrets).
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    splits {
        abi {
            isEnable = true
            reset()
            include(*abis.toTypedArray())
            isUniversalApk = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures { compose = true }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }

    sourceSets["main"].jniLibs.srcDir(rustJniDir)
    sourceSets["main"].java.srcDir(uniffiDir)

    packaging {
        jniLibs { useLegacyPackaging = false }
    }
}

kotlin {
    jvmToolchain(17)
}

// ---------------------------------------------------------------------------
// Rust core: cross-compile with cargo-ndk and generate the UniFFI Kotlin bindings.
// ---------------------------------------------------------------------------
val sdkDir: String = run {
    val lp = rootProject.file("local.properties")
    val fromFile = if (lp.exists()) lp.readLines().firstOrNull { it.startsWith("sdk.dir=") }?.substringAfter("=") else null
    fromFile ?: System.getenv("ANDROID_HOME") ?: "${System.getProperty("user.home")}/Library/Android/sdk"
}
val ndkDir = "$sdkDir/ndk/$ndkVer"
val home: String = System.getProperty("user.home")
val toolPath = listOf(
    "$home/.cargo/bin", "/opt/homebrew/opt/rustup/bin", "/opt/homebrew/bin", "/usr/local/bin",
    "$sdkDir/cmake/3.22.1/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin",
).joinToString(File.pathSeparator)
// Gradle's Exec resolves the executable with its own PATH, so pass an absolute cargo path.
val cargoBin = listOf("$home/.cargo/bin/cargo", "/opt/homebrew/opt/rustup/bin/cargo", "/opt/homebrew/bin/cargo")
    .firstOrNull { File(it).canExecute() } ?: "cargo"

val cargoNdkBuild by tasks.registering(Exec::class) {
    group = "rust"
    description = "Builds libterralink_core.so for $abis"
    workingDir = rustDir
    inputs.dir(rustDir.resolve("src"))
    inputs.file(rustDir.resolve("Cargo.toml"))
    inputs.dir(rustDir.resolve("../quickshare/src"))
    inputs.file(rustDir.resolve("../quickshare/Cargo.toml"))
    outputs.dir(rustJniDir)
    environment("PATH", toolPath)
    environment("ANDROID_NDK_HOME", ndkDir)
    environment("ANDROID_NDK_ROOT", ndkDir)
    environment("ANDROID_NDK", ndkDir)
    environment("CMAKE_GENERATOR", "Ninja")
    val args = mutableListOf(cargoBin, "ndk")
    abis.forEach { args += listOf("-t", it) }
    args += listOf("-P", "26", "-o", rustJniDir.get().asFile.absolutePath, "build", "--release", "--lib")
    commandLine(args)
}

val uniffiKotlin by tasks.registering(Exec::class) {
    group = "rust"
    description = "Generates UniFFI Kotlin bindings"
    workingDir = rustDir
    inputs.file(rustDir.resolve("src/terralink.udl"))
    inputs.file(rustDir.resolve("uniffi.toml"))
    outputs.dir(uniffiDir)
    environment("PATH", toolPath)
    commandLine(
        cargoBin, "run", "--quiet", "--release", "--features", "bindgen", "--bin", "uniffi-bindgen", "--",
        "generate", "src/terralink.udl", "--language", "kotlin", "--no-format", "--config", "uniffi.toml",
        "--out-dir", uniffiDir.get().asFile.absolutePath,
    )
}

tasks.named("preBuild") { dependsOn(cargoNdkBuild, uniffiKotlin) }

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation("${libs.jna.get()}@aar")
    testImplementation(libs.junit)
}
