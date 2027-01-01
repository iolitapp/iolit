plugins { id("com.android.application") }

// One version for the whole project: the workspace Cargo.toml.
val appVersion = Regex("(?m)^version = \"(\\d+)\\.(\\d+)\\.(\\d+)\"")
    .find(providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get())!!
    .groupValues.drop(1).map(String::toInt)

// The same channel as the desktop app and its mirrors. To try an update from
// this computer: -PupdateBase=http://10.0.2.2:8766/
val testBase = providers.gradleProperty("updateBase").orNull
val updateBases = testBase ?: listOf(
    "https://github.com/iolitapp/iolit/releases/download/app/",
    "https://raw.githubusercontent.com/iolitapp/iolit/mirror-android/",
    "https://cdn.jsdelivr.net/gh/iolitapp/iolit@mirror-android/",
).joinToString(" ")

android {
    namespace = "io.github.iolitapp.iolit"
    compileSdk = 36
    buildToolsVersion = "36.0.0"

    buildFeatures { buildConfig = true }

    defaultConfig {
        buildConfigField("String", "UPDATE_BASES", "\"$updateBases\"")
        manifestPlaceholders["cleartext"] = testBase != null
        applicationId = "io.github.iolitapp.iolit"
        minSdk = 26
        targetSdk = 36
        versionName = appVersion.joinToString(".")
        versionCode = appVersion[0] * 10000 + appVersion[1] * 100 + appVersion[2]
    }
    buildTypes {
        debug {
            applicationIdSuffix = ".test"
            versionNameSuffix = "-test"
        }
    }
    lint { abortOnError = true }
}
