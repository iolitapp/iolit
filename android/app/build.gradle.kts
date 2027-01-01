plugins { id("com.android.application") }

// One version for the whole project: the workspace Cargo.toml.
val appVersion = Regex("(?m)^version = \"(\\d+)\\.(\\d+)\\.(\\d+)\"")
    .find(providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get())!!
    .groupValues.drop(1).map(String::toInt)

android {
    namespace = "io.github.iolitapp.iolit"
    compileSdk = 36
    buildToolsVersion = "36.0.0"

    defaultConfig {
        applicationId = "io.github.iolitapp.iolit"
        minSdk = 26
        targetSdk = 36
        versionName = appVersion.joinToString(".")
        versionCode = appVersion[0] * 10000 + appVersion[1] * 100 + appVersion[2]
    }
    buildTypes {
        debug {
            applicationIdSuffix = ".test"
            versionNameSuffix = "-test2"
        }
    }
    lint { abortOnError = true }
}
