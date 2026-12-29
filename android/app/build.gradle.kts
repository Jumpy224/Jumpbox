plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// One version number for every platform: the one in Cargo.toml.
val jumpbox = Regex("(?m)^version = \"(\\d+)\\.(\\d+)\\.(\\d+)\"")
    .find(providers.gradleProperty("jumpboxVersion").orNull?.let { "version = \"$it\"" } // the updater's test
        ?: rootDir.resolve("../Cargo.toml").readText())!!.groupValues.drop(1).map { it.toInt() }

android {
    namespace = "io.github.jumpy224.jumpbox"
    compileSdk = 36
    defaultConfig {
        applicationId = "io.github.jumpy224.jumpbox"
        minSdk = 28
        targetSdk = 36
        versionName = jumpbox.joinToString(".")
        versionCode = jumpbox[0] * 1_000_000 + jumpbox[1] * 1_000 + jumpbox[2]
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard.pro")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures { buildConfig = true }
    providers.gradleProperty("jumpboxLibs").orNull?.let { sourceSets.getByName("main").jniLibs.setSrcDirs(listOf(it)) }
    // The release build, but signed with a throwaway key and installed next to the real app.
    buildTypes.create("preview") {
        initWith(buildTypes.getByName("release"))
        applicationIdSuffix = ".test"
        signingConfig = signingConfigs.getByName("debug")
    }
    lint { textReport = true; abortOnError = true; checkReleaseBuilds = false; disable += setOf("SetTextI18n", "SetJavaScriptEnabled", "GradleDependency", "AndroidGradlePluginVersion") }
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

dependencies {
    // Separate cookies for private tabs, and scripts that run before the page's own.
    implementation("androidx.webkit:webkit:1.14.0")
}
