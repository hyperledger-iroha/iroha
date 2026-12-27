import java.net.URI
import java.io.File
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
    `maven-publish`
    `java-library`
}

group = "org.hyperledger.iroha.sdk"
version = providers.gradleProperty("irohaSdkVersion")
    .orElse(providers.environmentVariable("IROHA_SDK_VERSION"))
    .orElse("0.1.0")
    .get()

val mobileSdkRepoDir = providers.gradleProperty("irohaSdkRepoDir")
    .orElse(rootProject.layout.buildDirectory.dir("mobile-sdk-maven").map { it.asFile.absolutePath })

repositories {
    mavenCentral()
}

dependencies {
    api(libs.okhttp)
    constraints {
        // Keep OkHttp's published transitive IO dependency on the reviewed current patch.
        api(libs.okio)
    }
    api(platform(libs.netty.bom))
    api(libs.netty.transport)
    implementation(libs.netty.handler)
    implementation(libs.netty.codec.http)
    testImplementation(libs.mockwebserver)
    implementation(libs.zstd.jni)
    implementation(libs.bcprov)
    implementation(libs.serialization.json)
    testImplementation(kotlin("test"))
    testImplementation(libs.junit.params)
}

java {
    sourceCompatibility = JavaVersion.VERSION_1_8
    targetCompatibility = JavaVersion.VERSION_1_8
}

kotlin {
    jvmToolchain(21)

    sourceSets.named("test") {
        kotlin.srcDir(rootProject.file("test-support/src"))
    }

    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_1_8)
        freeCompilerArgs.add("-Xjdk-release=8")
    }
}

// One Java assertion owner is compiled against both JVM and Android Kotlin consumers.
sourceSets.test {
    java.srcDir("src/sorafsJavaTest/java")
}

// Kotlin and Java manifest consumers also read the shared shape and nominal error vectors.
val contractInputs = files(
    rootProject.layout.projectDirectory.dir("../fixtures/kotodama").asFileTree.matching { include("*.json") },
    rootProject.layout.projectDirectory.file("../fixtures/zk/signed_attachments_v1/vectors.json"),
    rootProject.layout.projectDirectory.file("../crates/iroha_data_model/src/isi/registry/wire_ids.rs"),
)

// Java consumers are compiled against JDK 8 APIs, just like the Kotlin API.
tasks.withType<JavaCompile>().configureEach {
    options.release.set(8)
}

tasks.test {
    // Explorer display decoding is pinned to independent current Rust instruction frames.
    inputs.file(rootProject.layout.projectDirectory.dir("..").file(
        "crates/iroha_data_model/tests/fixtures/instruction_box_generated_identity_frames.json",
    ))
    // Complete Kotlin-produced IssueLoad frames are independently compared by the Rust
    // canonical registry test. Track both the external frozen identity and emitted output.
    inputs.file(rootProject.layout.projectDirectory.dir("..").file(
        "crates/iroha_data_model/tests/fixtures/instruction_record_generated_identity_frames.json",
    ))
    val issueLoadParityOutput = layout.buildDirectory.file("kagemusha-issue-load-parity.properties")
    outputs.file(issueLoadParityOutput)
    systemProperty("kagemusha.issueLoad.parityOutput", issueLoadParityOutput.get().asFile.absolutePath)
    val activateParityOutput = layout.buildDirectory.file("kagemusha-activate-parity.properties")
    outputs.file(activateParityOutput)
    systemProperty("kagemusha.activate.parityOutput", activateParityOutput.get().asFile.absolutePath)
    enableAssertions = true
    useJUnitPlatform {
        excludeTags("cuda-hardware")
    }
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json"),
    )
    // Dense Norito layout vectors and the dense transaction fixtures (norito.md, "Dense layout").
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/norito_dense/vectors.json"))
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/norito_rpc/transaction_fixtures.dense.json"),
    )
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/musubi/sdk_v1.json"))
    // Kaigi proofs, typed-call instructions, vouchers and refusals shared by every SDK.
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kaigi/private_proofs_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kaigi/session_instructions_v1.json"))
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/sdk/sorafs_transport_admission_v1.json"),
    )
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/musubi/instructions_v1.json"),
    )
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/crypto/ed25519_public_key_admission_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/governance/parliament_api_v1.json"))
    inputs.dir(rootProject.layout.projectDirectory.dir("..").dir("fixtures/governance/anonymous_ballot_http_v1"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("crates/iroha_aigis/tests/fixtures/empty-context.bin"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/account/multisig_wire_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/account/id_commitment_vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/account/address_vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/account/id_commitment_qr_vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/account/read_permission_policy_v1.hex"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/sdk/payment_qr_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/multisig/instruction_batch_hash_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/sdk/connect_journal_record_v1.hex"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/sumeragi/native_status_v1.tsv"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/sumeragi/native_lanes_v1.tsv"))
    inputs.dir(rootProject.layout.projectDirectory.dir("..").dir("fixtures/sumeragi/native-finality"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/validator_staking/norito_v1.tsv"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/numeric_v1_golden.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/torii/list_query/vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/da/ingest/pin_intent_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kagemusha/wallet_v1_vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kagemusha/wallet_account_check_code_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kagemusha/nearby_picture_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kagemusha/enrollment_service_v1_vectors.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/kagemusha/spartan_pq_ml_dsa_65.properties"))
    // Current identifier contracts consume the genuine Native DATA frame/signature fixtures.
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/soracloud/identifier_owner_execute_v1.json"))
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/soracloud/identifier_receipt_vectors_v1.json"))
    inputs.dir(rootProject.layout.projectDirectory.dir("..").dir("fixtures/petal"))
    inputs.files(contractInputs).withPropertyName("contractInputs")
    inputs.file(rootProject.layout.projectDirectory.dir("..").file("fixtures/zk/verifying_key_record_v1.json"))
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/privacy/exact12_typed_fixture_bundle_v1.norito.b64"),
    )
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/privacy/exact12_capability_manifest_v1.norito.b64"),
    )
    inputs.file(
        rootProject.layout.projectDirectory
            .dir("..")
            .file("fixtures/privacy/exact12_capability_manifest_v1.json"),
    )
    inputs.dir(
        rootProject.layout.projectDirectory
            .dir("..")
            .dir("fixtures/sorafs_manifest/appeal_finance"),
    )
    inputs.dir(
        rootProject.layout.projectDirectory
            .dir("..")
            .dir("fixtures/sorafs_manifest/reference_sdk"),
    )
    // OfflinePackageSurfaceV1Test pins KAGEMUSHA file names and ServiceLoader registrations
    // across the three SDK modules, so their names are test inputs.
    for (module in listOf("core-jvm", "client-android", "kagemusha-wallet-android")) {
        inputs.files(
            rootProject.layout.projectDirectory.dir("$module/src").asFileTree.matching {
                include { element ->
                    element.isDirectory ||
                        element.name.lowercase().startsWith("kagemusha") ||
                        element.path.contains("META-INF/services")
                }
            },
        ).withPropertyName("packageSurface-$module").ignoreEmptyDirectories()
    }

    // Release CI supplies a freshly built, isolated ABI-34 bridge. Local
    // development retains the conventional root target/debug fallback.
    val configuredNativeDir = System.getenv("IROHA_NATIVE_LIBRARY_PATH")
    val hostNativeDir = if (configuredNativeDir.isNullOrBlank()) {
        rootProject.projectDir.parentFile.resolve("target/debug")
    } else {
        file(configuredNativeDir)
    }
    // Rebuilding in place must invalidate test results even when the path is unchanged.
    inputs.files(hostNativeDir.resolve(System.mapLibraryName("connect_norito_bridge")))
        .withPropertyName("hostNativeBridge")
    systemProperty("java.library.path", hostNativeDir.absolutePath)
}

// Exercise the installed local Maven artifact without the project's production class directories.
// Publishing is a separate, explicit step. A pre-existing unrelated JAR cannot qualify.
tasks.register<Test>("verifyKotodamaJar") {
    group = "verification"
    description = "Run the Kotlin and Java Kotodama contract consumers against the installed core-jvm JAR."
    mustRunAfter("publishReleasePublicationToMobileSdkRepository")
    val sdkVersion = project.version.toString()
    val installed = mobileSdkRepoDir.map {
        File(it, "org/hyperledger/iroha/sdk/core-jvm/$sdkVersion/core-jvm-$sdkVersion.jar")
    }
    val built = tasks.jar.flatMap { it.archiveFile }
    val tests = sourceSets.test.get()
    val ordinary = tasks.test.get()
    val consumers = listOf(
        "KotodamaCallTableTest",
        "ContractManifestTest",
        "ContractManifestJavaConsumerTest",
        "HttpClientTransportTest.contractCallBoundaryConsumesSharedRustArgumentRecordFixture",
        "HttpClientTransportTest.contractCallPreservesUnitAndNestedOptionTags",
    )
    inputs.file(installed)
    inputs.file(built)
    inputs.files(contractInputs)
    testClassesDirs = tests.output.classesDirs
    classpath = files(installed) + tests.output + configurations.testRuntimeClasspath.get()
    systemProperty("java.library.path", ordinary.systemProperties.getValue("java.library.path"))
    enableAssertions = true
    useJUnitPlatform()
    filter {
        consumers.forEach { includeTestsMatching("org.hyperledger.iroha.sdk.client.$it") }
        includeTestsMatching("org.hyperledger.iroha.sdk.tx.SignedAttachmentVectorsTest")
        isFailOnNoMatchingTests = true
    }
    outputs.upToDateWhen { false }
    outputs.doNotCacheIf("Run the installed JVM consumers on this host") { true }
    doFirst {
        check(installed.get().readBytes().contentEquals(built.get().asFile.readBytes())) {
            "Installed core-jvm JAR differs from this build"
        }
        // Regression guard against a green cached ordinary test after a shared vector changes.
        check(ordinary.inputs.files.files.containsAll(contractInputs.files)) {
            "The ordinary JVM tests must track the shared contract fixtures and Rust wire IDs"
        }
    }
}

// Ordinary native parity may use CPU fallback. It cannot satisfy device evidence.
// TODO: implement JNI per-family completion receipts and mandatory physical controls.
tasks.register("cudaHardwareTest") {
    description = "Report the open Kotlin/JNI CUDA physical qualification gate."
    group = "verification"
    doLast {
        throw GradleException("CUDA JNI qualification is open: per-family completion receipts are not implemented. Ordinary native parity is not device evidence.")
    }
}

publishing {
    repositories {
        maven {
            name = "mobileSdk"
            url = uri(mobileSdkRepoDir.get())
        }
        providers.environmentVariable("IROHA_SDK_MAVEN_URL").orNull?.let { remoteUrl ->
            val endpoint = URI(remoteUrl)
            require(endpoint.scheme == "https" && !endpoint.host.isNullOrBlank() &&
                endpoint.rawUserInfo == null && endpoint.rawQuery == null && endpoint.rawFragment == null) {
                "IROHA_SDK_MAVEN_URL must be an HTTPS repository without embedded credentials"
            }
            val remoteUsername = providers.environmentVariable("IROHA_SDK_MAVEN_USERNAME").orNull
            val remotePassword = providers.environmentVariable("IROHA_SDK_MAVEN_PASSWORD").orNull
            require((remoteUsername == null) == (remotePassword == null) &&
                (remoteUsername == null || remoteUsername.isNotBlank() && remotePassword!!.isNotBlank())) {
                "Remote Maven credentials must be a complete runtime-only pair"
            }
            maven {
                name = "remoteSdk"
                url = endpoint
                isAllowInsecureProtocol = false
                if (remoteUsername != null) {
                    credentials {
                        username = remoteUsername
                        password = remotePassword
                    }
                }
            }
        }
    }

    publications {
        create<MavenPublication>("release") {
            from(components["java"])
            groupId = "org.hyperledger.iroha.sdk"
            artifactId = "core-jvm"
        }
    }
}

// Runnable local proof example. A same-source JNI bridge is required; no network is contacted.
tasks.register<JavaExec>("confidentialRedemptionExample") {
    description = "Generate and locally verify one confidential full-redemption proof."
    group = "verification"
    dependsOn(tasks.testClasses)
    classpath = sourceSets.test.get().runtimeClasspath
    mainClass.set("org.hyperledger.iroha.sdk.examples.ConfidentialRedemptionExample")
    val nativeDirectory = providers.environmentVariable("IROHA_NATIVE_LIBRARY_PATH")
        .orElse(rootProject.projectDir.parentFile.resolve("target/debug").absolutePath)
    systemProperty("java.library.path", nativeDirectory.get())
}

// Explicit local replay of public proof artifacts. No fixture is bundled with the SDK.
// The same-source JNI bridge verifies every signature.
tasks.register<JavaExec>("replaySpartanPqExchange") {
    description = "Verify the signed_spartan_exchange export supplied through --args."
    group = "verification"
    dependsOn(tasks.testClasses)
    classpath = sourceSets.test.get().runtimeClasspath
    mainClass.set("org.hyperledger.iroha.sdk.offline.SpartanPqExchangeReplay")
    val nativeDirectory = providers.environmentVariable("IROHA_NATIVE_LIBRARY_PATH")
        .orElse(rootProject.projectDir.parentFile.resolve("target/debug").absolutePath)
    systemProperty("java.library.path", nativeDirectory.get())
}
