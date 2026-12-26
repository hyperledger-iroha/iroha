# norito-java

`norito-java` is a JDK 21 reference implementation of the
Norito serialization codec. It mirrors the behaviour of the Rust and Python
implementations so tooling can construct and inspect deterministic payloads
with one explicit Zstandard JNI runtime dependency.

## Features
- Header parsing/serialization (`NRT0`, major 0 with fixed v1 minor `0x00`) with CRC64-XZ validation
- Layout flags: `0x00` (fixed-width u64 length prefixes) and `0x02`
  (`COMPACT_LEN`, varint length prefixes); every other flag bit is rejected
- Adapters for signed/unsigned integers, booleans, UTF-8 strings, byte arrays,
  options (`Optional`), sequences, maps, and structs
- Canonical type-name schema hashing
- Columnar helpers and adaptive AoS layouts for `(u64, String, boolean)`,
  `(u64, Optional<String>, boolean)`, `(u64, Optional<u32>, boolean)`,
  `(u64, bytes)`, `(u64, bytes, boolean)` (including optional bytes), and
  `(u64, enum(Name|Code), boolean)` rows
- Typed compression profiles (`FAST`, `BALANCED`, and `COMPACT`) that choose
  Zstandard levels automatically for the encoded payload size.
- CLI inspector `NoritoDump` for quick header introspection
- Streaming resume helpers (`KeyUpdateState`/`ContentKeyState`) plus baseline RLE
  block decoding with explicit end-of-block validation.
- Zero-copy decode helpers for `ByteBuffer` payloads and CRC64 parity across
  buffer-backed inputs.

## Rust trait parity
The JVM binding follows the Rust `NoritoSerialize`/`NoritoDeserialize`
contracts and the ergonomics exposed through `norito::codec::Encode`/`Decode`.
`NoritoCodec.encode(...)` and `NoritoCodec.decode(...)` therefore align with
the trait guidance refreshed in `norito.md`, keeping high-level callers in sync
across Rust, Python, and Java.

### Runtime dependency (v0.1.0)
- Zstandard support is part of the release codec, so the published artifact depends directly on
  `com.github.luben:zstd-jni:1.5.7-25` and fails at linkage time if that dependency is broken.

## Runtime qualification

The canonical JVM codec and its Java-source runtime consumers live in
[`kotlin/core-jvm`](../../kotlin/core-jvm). Run from the repository root:

```bash
cd kotlin
./gradlew :core-jvm:test --tests 'org.hyperledger.iroha.sdk.norito.*' --console=plain
```

In `core-jvm`, the JDK 21 toolchain enforces JDK 8 APIs for both Java and
Kotlin sources. Gradle enables test assertions. The separate Java implementation
in this directory targets Java 21 and remains pending JVM consumer migration.

## Usage Example
```java
import java.util.List;
import org.hyperledger.iroha.norito.*;

TypeAdapter<List<Long>> adapter = NoritoAdapters.sequence(NoritoAdapters.uint(64));
byte[] payload = NoritoCodec.encode(List.of(1L, 2L, 3L), "iroha.demo.Numbers", adapter);
List<Long> decoded = NoritoCodec.decode(payload, adapter, "iroha.demo.Numbers");
```

Run the CLI from the repository root to inspect a framed Norito payload.
The example uses the Kotlin Gradle wrapper and a Unix classpath.

```bash
kotlin/gradlew -p java/norito_java classes writeRuntimeClasspath
build=java/norito_java/build
java -cp "$build/classes/java/main:$(cat "$build/runtime-classpath.txt")" \
  org.hyperledger.iroha.norito.NoritoDump fixtures/norito_rpc/burn_asset.norito
```

## Packaging
Publish the Java artifact locally from the repository root.

```bash
kotlin/gradlew -p java/norito_java publishToMavenLocal -PnoritoJavaVersion=0.1.0
```

Use the published coordinates (group `org.hyperledger.iroha`, artifact `norito-java`):

```kotlin
repositories {
    mavenLocal()
}

dependencies {
    implementation("org.hyperledger.iroha:norito-java:0.1.0")
}
```

```xml
<dependency>
  <groupId>org.hyperledger.iroha</groupId>
  <artifactId>norito-java</artifactId>
  <version>0.1.0</version>
</dependency>
```

### Bundling `zstd-jni`
`NoritoCodec.CompressionConfig.zstdProfile` and `zstd(level)` choose a compression
level. The codec calls `com.github.luben:zstd-jni` when compressing or
decompressing a Zstandard payload. Gradle and Maven consumers receive version
`1.5.7-25` transitively from `norito-java`; do not add a second optional backend or probe for one.
If dependency constraints are managed centrally, keep the resolved version aligned:

```kotlin
// build.gradle.kts
dependencies {
    implementation("com.github.luben:zstd-jni:1.5.7-25")
}
```

On Android, ensure the required ABIs are packaged. For example:

```kotlin
android {
    defaultConfig {
        ndk {
            abiFilters += setOf("arm64-v8a", "armeabi-v7a")
        }
    }
    packaging {
        jniLibs.keepDebugSymbols += "**/libzstd-jni.so"
    }
}
```

Server-side or desktop JVM deployments need no additional setup beyond the transitive runtime
dependency. Compression is not feature-gated and there is no optional-backend probe.

## Maintenance & Sync
Run `scripts/check_norito_bindings_sync.sh` from the repository root to check
schema hashes and columnar encoding. The Python helper tests `python/norito_py`
and the Kotlin-owned JVM codec, including Java-source consumers. It does not
execute the duplicate Java implementation in this directory. To opt in during
a local Cargo build, set `NORITO_CHECK_BINDINGS_SYNC=1`.

> Streaming manifests, control frames, and telemetry adapters now ship under
> `NoritoStreaming`, while baseline RLE decoding and resume state helpers live
> in `NoritoStreamingCodec` and `NoritoStreaming` respectively.

### October 2025

- Reviewed parity after Rust Norito refactored ChaCha20/XChaCha20 key and
  nonce helpers. No updates were necessary in the Java bindings; this note
  documents the sync point for the binding check.

### December 2026

- Rust Norito restricted debug-only environment toggles (`NORITO_TRACE` and
  GPU/parallel stage1 transition hooks) to debug/test builds and now uses fixed
  defaults in release mode. The Java binding exposes no environment overrides,
  so behaviour remains aligned; this note records the parity check for the
  release-mode change.

## Installation (JDK 21 on macOS)
After installing a macOS JDK 21 distribution, select it and verify the version.

```bash
export JAVA_HOME=$(/usr/libexec/java_home -v 21)
"$JAVA_HOME/bin/java" -version
```

## License
Licensed under the Apache License, Version 2.0. See `LICENSE` for details.
