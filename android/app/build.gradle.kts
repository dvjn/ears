import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val appVersion = "0.7.1" // x-release-please-version
val repoRoot = rootProject.projectDir.parentFile
val coreSources = files(
    "$repoRoot/Cargo.toml",
    "$repoRoot/Cargo.lock",
    fileTree("$repoRoot/core") { include("Cargo.toml", "src/**") },
    fileTree("$repoRoot/ffi") { include("Cargo.toml", "src/**", "*.rs") },
    fileTree("$repoRoot/vendor/tinyasr") { include("Cargo.toml", "src/**") },
)

android {
    namespace = "dev.dvjn.ears"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "dev.dvjn.ears"
        minSdk = 26
        targetSdk = 36
        // Only the ABIs the Rust core is built for; JNA ships all of them.
        ndk { abiFilters += (findProperty("ears.abis") as String).split(",") }
        versionName = appVersion
        versionCode = appVersion.split(".").map { it.toInt() }.let { (major, minor, patch) ->
            major * 10000 + minor * 100 + patch
        }
    }

    // The release key, where there is one. Android only updates an app with one signed by the same key.
    System.getenv("ANDROID_KEYSTORE_FILE")?.let { path ->
        signingConfigs.create("release") {
            storeFile = file(path)
            storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
            keyAlias = "ears"
            keyPassword = storePassword
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    // The generated UniFFI bindings call into the Rust library through JNA.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    testImplementation("junit:junit:4.13.2")
}

// The Rust core, built as libears_ffi.so for each ABI.
abstract class BuildCore @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val sdkDir: Property<String>
    @get:Internal abstract val repoRoot: DirectoryProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun build() {
        exec.exec {
            workingDir = repoRoot.get().asFile
            environment("ANDROID_HOME", sdkDir.get())
            commandLine(
                listOf("cargo", "ndk") + abis.get().flatMap { listOf("-t", it) } +
                    listOf("-P", "26", "-o", outputDir.get().asFile.path, "build", "-p", "ears-ffi", "--release", "--locked", "--target-dir", "target"),
            )
        }
    }
}

// Kotlin bindings for the core, generated from the API the Rust code declares.
abstract class GenerateBindings @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal abstract val repoRoot: DirectoryProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val sources: ConfigurableFileCollection
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val root = repoRoot.get().asFile
        val out = outputDir.get().asFile
        out.deleteRecursively()
        exec.exec {
            workingDir = root
            commandLine("cargo", "build", "-p", "ears-ffi", "--locked", "--target-dir", "target")
        }
        // Library mode reads the API from an unstripped build of the host library.
        val lib = if (System.getProperty("os.name").startsWith("Mac")) "libears_ffi.dylib" else "libears_ffi.so"
        exec.exec {
            workingDir = root
            commandLine(
                "cargo", "run", "-q", "-p", "ears-ffi", "--locked", "--target-dir", "target", "--features", "cli", "--bin", "uniffi-bindgen", "--",
                "generate", "--library", "target/debug/$lib", "--language", "kotlin",
                "--out-dir", out.path, "--no-format",
            )
        }
    }
}

val buildCore = tasks.register<BuildCore>("buildCore") {
    abis.set((findProperty("ears.abis") as String).split(","))
    sdkDir.set(androidComponents.sdkComponents.sdkDirectory.map { it.asFile.path })
    repoRoot.set(rootProject.layout.projectDirectory.dir(".."))
    sources.from(coreSources)
    outputDir.set(layout.buildDirectory.dir("generated/jniLibs"))
}

val generateBindings = tasks.register<GenerateBindings>("generateBindings") {
    repoRoot.set(rootProject.layout.projectDirectory.dir(".."))
    sources.from(coreSources)
    outputDir.set(layout.buildDirectory.dir("generated/uniffi"))
}

androidComponents.onVariants { variant ->
    variant.sources.jniLibs?.addGeneratedSourceDirectory(buildCore, BuildCore::outputDir)
    variant.sources.kotlin?.addGeneratedSourceDirectory(generateBindings, GenerateBindings::outputDir)
}
