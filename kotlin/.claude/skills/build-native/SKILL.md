---
name: build-native
description: Build connect_norito_bridge native .so files from Rust source. Use when user says "build native", "build .so", "rebuild native libs", "update native bridge", or "cargo ndk build".
---

# Build Native Libraries

Builds `libconnect_norito_bridge.so` for Android from the Rust crate at
`crates/connect_norito_bridge` in the Iroha repository. The authoritative
shipping bytes are the canonically stripped generated outputs consumed by the
`client-android` AAR, never a source-tree `jniLibs` directory.

## Prerequisites

Run Gradle from `kotlin/`. Follow [the Android native build instructions](../../../README.md#step-2-build-native-libraries-for-client-android)
to configure the build environment, including the product's public wallet
runtime authority and Ed25519 trust key. The native build requires both
`MOBILE_SDK_WALLET_RUNTIME_AUTHORITY` and
`MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX`.

- Use JDK 21, Android SDK Platform 37, NDK r30 (`30.0.16248370`), Python 3.12,
  Rust 1.99.1 and cargo-ndk 4.1.2. Set `ANDROID_NDK_HOME` to the pinned NDK.
- Select an existing canonical, writable, non-symbolic
  `MOBILE_SDK_ANDROID_ARTIFACT_DIR` outside the Iroha source tree for release
  builds. The SDK README documents the separate local integration route.
- Install all three Rust targets. The ordinary build requires `arm64-v8a`,
  `armeabi-v7a` and `x86_64` together.

```bash
rustup target add --toolchain 1.99.1 aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
```

## Build with Gradle

```bash
./gradlew :client-android:buildNativeLibs
```

The task reads the optional `iroha.dir` from `local.properties`. By default,
it uses the parent of `kotlin/`. Gradle invokes cargo-ndk once per ABI with
the authenticated repository manifest and lock, offline dependency resolution,
one job and incremental compilation disabled. Populate the Cargo cache before
building. Keep compiler overrides and bootstrap settings unset.

The sole build mode is `production`. The fixed `privacy-production-enabled`
Cargo feature records the build recipe. Gradle rejects the removed
`privacyProductionEnabled` property. It checks the dependency-closure source
seal, stages only the expected library for each ABI and strips generated copies
with the selected NDK. The generated manifest binds the source fingerprint and
the sizes and hashes of the raw and stripped files.

Ordinary debug and release variants package the generated libraries and
provenance. The managed JVM unit tests do not launch the native build.
Keep `src/main/jniLibs` empty. Gradle excludes it from packaging.

## Verify

From `kotlin/`, check the generated outputs. Assemble the release AAR separately
to inspect its embedded manifest.

```bash
build_root="$MOBILE_SDK_ANDROID_ARTIFACT_DIR/gradle-build/iroha_kotlin_sdk/client-android"
for abi in arm64-v8a armeabi-v7a x86_64; do
  test -s "$build_root/generated/jniLibs/production/$abi/libconnect_norito_bridge.so" || exit 1
done
test -s "$build_root/generated/nativeProvenance/production/iroha/native-build-provenance-v1.json"
./gradlew :client-android:assembleRelease
unzip -p "$build_root/outputs/aar/client-android-release.aar" \
  assets/iroha/native-build-provenance-v1.json
```

For full Android artifact validation, first prepare the matching Kotlin
`core-jvm` JAR, both Android release AARs and their generated publication POMs.
From the repository root, use a separate external target directory for source
authentication and run the artifact checker.

```bash
export CARGO_TARGET_DIR="$MOBILE_SDK_ANDROID_ARTIFACT_DIR/source-seal-cargo"
mkdir -p "$CARGO_TARGET_DIR"
scripts/check_mobile_sdk_artifacts.sh --android-only --require-built-android
```
