plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val skipRustBuild = providers.gradleProperty("skipRustBuild")
    .map { it.equals("true", ignoreCase = true) }
    .orElse(false)

android {
    namespace = "dev.openguyzware.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.openguyzware.android"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0-m8"

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    val keystorePath = System.getenv("OGW_KEYSTORE_PATH")
    val hasReleaseKeystore = !keystorePath.isNullOrBlank() && file(keystorePath).isFile

    signingConfigs {
        if (hasReleaseKeystore) {
            create("release") {
                storeFile = file(keystorePath!!)
                storePassword = System.getenv("OGW_KEYSTORE_PASSWORD") ?: ""
                keyAlias = System.getenv("OGW_KEY_ALIAS") ?: ""
                keyPassword = System.getenv("OGW_KEY_PASSWORD") ?: ""
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Always sign release APKs (using release keystore if supplied, else debug keystore)
            // so CI/release artifacts are immediately sideloadable on Android devices.
            signingConfig = if (hasReleaseKeystore) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isDebuggable = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        prefab = true
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }
}

val workspaceRoot = rootProject.projectDir.parentFile
val jniLibsDir = layout.projectDirectory.dir("src/main/jniLibs").asFile

val buildRustAndroid by tasks.registering(Exec::class) {
    group = "build"
    description = "Compiles crates/ogw-android for arm64-v8a via cargo-ndk (GameActivity + Vulkan/GLES + AAudio)"
    onlyIf { !skipRustBuild.get() }
    workingDir = workspaceRoot
    val isRelease = gradle.startParameter.taskNames.any { it.contains("Release", ignoreCase = true) }
    val args = mutableListOf(
        "cargo", "ndk",
        "-t", "arm64-v8a",
        "-o", jniLibsDir.absolutePath,
        "build",
        "-p", "ogw-android",
        "--no-default-features",
        "--features", "game-activity"
    )
    if (isRelease) {
        args += "--release"
    }
    commandLine(args)
}

tasks.named("preBuild") {
    dependsOn(buildRustAndroid)
}

dependencies {
    implementation("androidx.annotation:annotation:1.9.1")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.documentfile:documentfile:1.0.1")
    implementation("androidx.games:games-activity:3.0.5")
}
