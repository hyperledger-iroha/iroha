# Norito Java Library Design (JDK 21)

## Goals
- Provide a pure-Java reference implementation of the Norito serialization
  codec that mirrors the Rust implementation semantics and the Python port.
- Target JDK 21 with one pinned, direct `zstd-jni` dependency for the release compression codec.
- Offer composable adapters for encoding/decoding common types (primitives,
  strings, byte slices, options, sequences, structs) and expose
  high-level helpers for typical usage.
- Maintain deterministic behaviour and identical header/CRC handling to Rust and
  Python implementations.

## Scope for v0.1.0
- Header support: encode/decode `NoritoHeader` with validation of magic, version
  (major 0, minor 0x00), payload length, checksum (CRC64-XZ), flags, and
  compression byte.
- Compression: support `COMPRESSION_NONE` and Zstandard through the direct, pinned
  `com.github.luben.zstd.Zstd` dependency. The encoder and decoder have no reflective discovery or
  optional-backend branch.
- Flag support: Norito v1 defines only `0x00` (fixed-width u64 length
  prefixes) and `COMPACT_LEN` (`0x02`, varint length prefixes), mirroring the
  Rust flag byte. Every other bit is reserved and rejected by `NoritoHeader`,
  `NoritoCodec.encodeAdaptive` and `NoritoCodec.DecodeFlagsGuard`. The Java
  defaults mirror Rust by enabling compact per-value lengths
  (`DEFAULT_FLAGS = COMPACT_LEN`, `0x02`); callers may explicitly select the
  fixed-width V1 layout with flags `0x00`.
- CRC64 implementation: table-driven CRC64-XZ (reflected ECMA polynomial) matching Rust/Python.
- Varint helpers: 7-bit LEB128 encoding/decoding for compact length prefixes.
- Type adapters: generic interface `TypeAdapter<T>` with concrete adapters for
  unsigned/signed integers (8–64 bit), booleans, UTF-8 strings, byte arrays
  (variable and fixed-length), optional values, sequences
  (length-delimited elements), maps (sequence of key-value tuples), and
  structs (fields in declaration order).
- Struct support: `StructAdapter` encodes exact Map-backed values and supports typed decode
  factories. Missing fields and object-property discovery are rejected; fields are encoded in
  declaration order without a presence bitset or size table.
- High-level API: `NoritoCodec.encode(value, schema, adapter, flags)` and
  `NoritoCodec.decode(bytes, adapter, schema)` with builder helpers exposed via
  `NoritoAdapters` (static factory methods).
- Streaming helpers: `NoritoStreaming` provides enums, records, and adapters for
  NSC manifests, telemetry, and control frames, sharing discriminant ordering
  and fixed-length hash/signature handling with the Rust codec.
- Streaming resume parity: `KeyUpdateState`/`ContentKeyState` snapshot helpers
  plus baseline RLE block decoding with explicit end-of-block validation.
- Columnar helpers: NCB/AoS layouts for `(u64, String, boolean)`,
  `(u64, Optional<String>, boolean)`, `(u64, Optional<u32>, boolean)`,
  `(u64, bytes)`, `(u64, bytes, boolean)` (including optional bytes), and
  `(u64, enum(Name|Code), boolean)` rows.
- Schema hashing: first 16 bytes of domain-separated SHA-256 over the canonical type name.
- CLI utility: `NoritoDump` prints header fields for inspection.
- Java-source tests in Kotlin's `core-jvm` cover header roundtrips, primitives,
  sequences, options, struct adapters, checksum mismatches, streaming telemetry
  and control frames.

## Directory Layout
- `java/norito_java/src/main/java/org/hyperledger/iroha/norito/`
  - `NoritoHeader`, `CRC64`, `Varint`, `NoritoEncoder`, `NoritoDecoder`,
    `TypeAdapter`, adapter classes, `NoritoCodec`, `NoritoAdapters`, `SchemaHash`,
    `Result`, and CLI `NoritoDump`.
- Runtime qualification lives in Kotlin's `core-jvm` module. Its Java-source
  `NoritoJavaConsumerTest` exercises the Kotlin-owned implementation, including
  every assertion from the former Java harness.

## Testing

Run `cd kotlin && ./gradlew :core-jvm:test --tests
'org.hyperledger.iroha.sdk.norito.*' --console=plain` from the repository root.
The test runtime enables assertions, and Java consumers compile against JDK 8.

## Compression Profiles & Packaging
- `NoritoCodec.CompressionConfig.zstdProfile(profile, payloadLen)` accepts the typed `FAST`,
  `BALANCED`, and `COMPACT` profiles. The levels mirror the Python
  binding so tests remain aligned across languages:

  | Profile   | Payload size (bytes) → Zstandard level |
  |-----------|----------------------------------------|
  | `FAST`    | `[0, 64 KiB) → 1`, `[64 KiB, 512 KiB) → 2`, `[512 KiB, 4 MiB) → 3`, `≥ 4 MiB → 4` |
  | `BALANCED`| `[0, 64 KiB) → 3`, `[64 KiB, 512 KiB) → 5`, `[512 KiB, 4 MiB) → 7`, `≥ 4 MiB → 9` |
  | `COMPACT` | `[0, 64 KiB) → 7`, `[64 KiB, 512 KiB) → 11`, `[512 KiB, 4 MiB) → 15`, `≥ 4 MiB → 19` |

  The profile helper rejects negative payload lengths. Explicit `zstd(level)`
  calls reject levels outside `[1, 22]`.
- Follow the [local publishing instructions](README.md#packaging) for
  `org.hyperledger.iroha:norito-java`.
- Packaging guidance for the JNI backend:
  1. Consume the transitive `com.github.luben:zstd-jni:1.5.7-25` dependency from `norito-java` and
     keep any centrally constrained version aligned.
  2. For Android, align the application ABI filters with the shipped native
     libraries and keep debug symbols for `libzstd-jni.so` when useful for
     crash triage.
  3. Treat missing or broken JNI linkage as a packaging error; there is no optional codec path.

## Panama Acceleration Notes
- norito-java currently avoids the Foreign Function & Memory API to keep the
  artifact usable with Android and Java 21 toolchains; buffer paths operate
  on `ByteBuffer` without preview or Panama dependencies.
- The Kotlin `core-jvm` codec is the canonical JVM implementation for Kotlin
  and Java consumers.

## Maintenance Notes
- Run `scripts/check_norito_bindings_sync.sh` to check the Python and Kotlin
  codecs, including Java callers of the Kotlin implementation. The Norito
  Rust crate's `build.rs` keeps ordinary Cargo builds lightweight and only runs
  the sync guard when `NORITO_CHECK_BINDINGS_SYNC=1` is set.
