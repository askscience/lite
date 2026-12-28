plugins { id("com.android.application") }

android {
    namespace = "eu.liteaura.phone"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig {
        applicationId = "eu.liteaura.phone"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.0.1"
    }
    // The library comes from build.sh, for the processors it was built for.
    sourceSets["main"].jniLibs.directories.add("../native/out")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
