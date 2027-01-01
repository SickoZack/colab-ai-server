import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 37
    namespace = "com.colabaiserver.rust"
    defaultConfig {
        // http:// is needed by the browser of the agent (sites without https, the apps it tries on 127.0.0.1) and by the
        // GPU reached through Tailscale (http://100.x.y.z, already encrypted)
        manifestPlaceholders["usesCleartextTraffic"] = "true"
        applicationId = "com.colabaiserver.rust"
        minSdk = 24
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    buildTypes {
        getByName("debug") {
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

// What the page does when the process that draws it falls (Falls.kt). The client of the page is written by wry at every build,
// and the way wry has to add something to it is kept empty by Tauri: the line is put in before Kotlin reads the file.
val liftPage = tasks.register("liftPage") {
    val client = file("src/main/java/com/colabaiserver/rust/generated/RustWebViewClient.kt")
    outputs.upToDateWhen { false }
    doLast {
        val text = client.readText()
        if ("Falls.page" !in text) {
            val at = "\n}\n\nprivate object CustomProtocolHostGuard"
            check(text.split(at).size == 2) { "RustWebViewClient.kt is not as it was: see liftPage in app/build.gradle.kts" }
            client.writeText(text.replace(at, "\n    override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean = Falls.page(view, detail)$at"))
        }
    }
}
tasks.matching { it.name.startsWith("rustBuild") }.configureEach { finalizedBy(liftPage) }
tasks.matching { it.name.startsWith("compile") && it.name.endsWith("Kotlin") }.configureEach { dependsOn(liftPage) }
liftPage.configure { mustRunAfter(tasks.matching { it.name.startsWith("rustBuild") }) }

apply(from = file("tauri.build.gradle.kts"))
