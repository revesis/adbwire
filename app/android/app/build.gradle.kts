plugins {
    id("com.android.application")
}

val buildRustJni by tasks.registering(Exec::class) {
    workingDir(rootProject.file("../.."))
    commandLine("bash", "scripts/build-jni.sh")
}

// Only packaging needs the native library. Host tests and lint do not.
tasks.matching { it.name.matches(Regex("merge\\w+JniLibFolders")) }.configureEach {
    dependsOn(buildRustJni)
}

android {
    namespace = "dev.adbwire.adbwire"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    sourceSets.getByName("main").jniLibs.directories.add("../../build/adbwire-jni")

    defaultConfig {
        applicationId = "dev.adbwire.adbwire"
        minSdk = 30
        targetSdk = 36
        // Both must increase for the in-app updater to accept a release.
        versionCode = 9
        versionName = "0.0.9"
        ndk { abiFilters += "arm64-v8a" }
    }

    buildFeatures { viewBinding = true }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildTypes {
        release {
            // Development signing only. Production signing is not set up.
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.all { it.maxParallelForks = 2 }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("com.google.android.material:material:1.13.0")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
}
