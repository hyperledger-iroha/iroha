# Norito

This crate bundles the Norito serialization core along with optional
procedural macros. Norito includes a CRC64-XZ integrity checksum with
portable and hardware-accelerated implementations (x86_64 CLMUL, aarch64 PMULL).

Fixed-width numeric I/O uses stack buffers, `read_exact`, and the standard
library's `from_le_bytes`/`to_le_bytes`. Payload implementations write numeric
bytes through `Encoder::write_all`; Norito exposes no general byte-order traits.
Header validation remains field ordered, and incomplete fields fail with an I/O
error without allocating from an untrusted declared length.

## Derive macros

The companion crate `norito_derive` houses Norito's procedural macros and is
compiled with `proc-macro = true`. Rust requires procedural macro crates to be
pure macro packages; they cannot also expose normal library items. For that
reason `norito_derive` must remain separate and the macros cannot live directly
inside `norito`.

`norito` always re-exports its derive macros. By default, it enables
`compression`, `columnar`, `json`, and `json-std-io`. Panic containment is
always enabled for fallible decoders. If you disable default features, add back
only the runtime facilities you need, e.g.:

```toml
[dependencies]
# Derive macros remain available without default runtime facilities.
norito = { version = "*", default-features = false }
# Or enable compression explicitly.
# norito = { version = "*", default-features = false, features = ["compression"] }
```

The payload traits are independent of typed frames. `SerializePayload` owns
bare serialization and size methods; `DeserializePayload<'a>` owns reconstruction
within a bounded archived payload context. Their derives emit payload codecs.
`NoritoSerialize` and `NoritoDeserialize` are blanket implementations for owners
that implement the corresponding payload trait and `NoritoSchema`.

Declare each frame identity once with `#[derive(NoritoSchema)]` and
`#[norito_schema(name = "protocol.name")]`. An optional `frame = "protocol.root"`
projects a borrowed root to an owned record's frame. The fixed
`schema::identity::frame_hash` selects the same header digest for both directions.
Schema inspection features do not alter it; codec derives reject the retired
`#[norito(schema_name = "...")]` attribute.

Bare `Encode` requires `SerializePayload`; bare `Decode` requires
`for<'de> DeserializePayload<'de> + SerializePayload`. Field and container
reconstruction uses those payload contracts. Generic frame callers explicitly
require `NoritoSerialize`/`NoritoDeserialize`; bare codec bounds do not imply them.

### Derive attributes

Norito helper attributes form a closed set. Every derive validates container,
variant, and field attributes before generating code; unknown keys, malformed
values, and duplicate options are compile-time errors. In particular,
`#[norito(transparent)]` and `#[norito(untagged)]` are not supported and are
rejected instead of being treated as representation directives. A tuple
newtype retains its structural tuple representation (including a one-element
JSON array) unless its field uses an explicitly supported field helper.

The supported field-level attributes are:

- `#[norito(rename = "other")]` renames the field for the serialized
  representation. While the current binary format does not store field names,
  this allows schemas to remain compatible across languages.
- `#[norito(skip)]` omits the field entirely. During deserialization the field
  is filled with [`Default::default`].
- `#[norito(default)]` supplies [`Default::default`] when a JSON field is
  absent. It does not alter the binary layout: every non-skipped binary field
  remains mandatory and must be encoded canonically.
- `#[norito(default = "path::to::function")]` behaves the same way for JSON,
  calling the function when that JSON field is absent. Binary decoders never
  synthesize omitted positional fields from either form.
- `#[norito(skip_serializing_if = "path::to::predicate")]` conditionally
  omits a JSON field.
- `#[norito(with = "path::to::module")]` delegates JSON serialization and
  deserialization to the named helper module.
- `#[norito(json = "path::to::module")]` is the compact equivalent for fields
  whose helper module supplies `serialize`, `deserialize`, and the checked
  `serialize_bounded` function.
- `#[norito(bounded_with = "path::to::function")]` supplies only the checked
  writer and can be paired with `with` when the functions are not colocated.
- `#[norito(flatten)]` flattens a named field into its enclosing JSON object.

Container-level options are `rename_all`,
`deny_unknown_fields`, `decode_from_slice`, `reuse_archived`, `validate`,
`no_fast_from_json`, `tag`, and `content`. Enum variants support only
`#[norito(rename = "other")]`. On an enum, `rename_all` names the variants. The
fields of a struct variant keep their Rust names unless they have their own
`rename`.

`#[norito(validate = "path::to::function")]` applies fallible validation after
binary reconstruction. The function consumes the owner and returns
`Result<Self, norito::Error>`; errors propagate unchanged. `Decode`,
`NoritoDeserialize` and `DeserializePayload` derives invoke it once per
successful reconstruction, including generated slice decoders and unit records.
Serializers and JSON decoders do not invoke it. The hook must preserve canonical
fields rather than normalize input; it can call the owner's checked constructor.

Attributes accepted for coordination between different Norito derives are
still validated even when a particular derive does not consume their value.

## Benchmarks

The `benches/` directory contains Criterion-based Norito serialization,
compression, and columnar-layout micro-benchmarks.

- `ncb_sink_vs_vec`: compares NCB encoders using a simple `Vec<u8>` growth pattern vs the internal `ByteSink` with aligned growth and coalesced writes.
  Run: `cargo bench -p norito --bench ncb_sink_vs_vec`.
- `cargo bench -p norito --bench crc64_simd -- rpc_` measures payload checksums
  and complete frame validation across the checked-in RPC transaction fixtures.
- `cargo bench -p norito --bench ncb_combo -- combo_name_selection` measures
  columnar encoding with short repeated, long repeated or unique names, and
  reports the encoded size. The half-distinct case uses 1,024 rows and 512 long labels.
- `cargo bench -p norito --features bench-internal --bench ncb_vs_aos -- adaptive_u64_str_bool`
  measures three-column string encoding for sequential and widely separated IDs
  across six 1,024-row workloads. It prints the encoded size of each workload.
- `cargo bench -p norito --features bench-internal --bench ncb_vs_aos -- four_column_byte_rows`
  compares forced NCB and adaptive encoding for 1,024 byte rows with nearby or
  widely spaced integer values. It reports the encoded byte lengths and tags.
- `cargo bench -p norito --features bench-internal --bench ncb_vs_aos -- aos_string_rows`
  measures encoding and decoding of three- and four-column AoS bodies with
  text or byte fields at 8, 64 and 1,024 rows.
- `cargo bench -p iroha_data_model --features norito/node-codec --bench chain_wire -- history_archive`
  prints compressed archive sizes and measures adaptive encoding for the signed RPC
  transactions and the pinned three-block history.
  The benchmark also measures batching records into an ordinary Norito vector and
  checks each restored record against its original versioned wire. A batch is
  read as a unit. Kura persists the canonical `SignedBlockWire` for each block.
  The `_storage_encode` cases measure individually encoded dense storage frames.
  The `_storage_read` and `_individual_read` cases each decode one record per
  iteration from the storage and adaptive frames respectively.
  The same benchmark accepts the filters `rpc_versioned_decode` and
  `first_release_genesis_wire_decode` for end-to-end canonical decoding.

`examples/codec_cpu_profile.rs` reports binary encode, decode and
`decode_canonical` cost per operation in thread CPU time, which stays
meaningful on a loaded machine where wall-clock benchmarks do not. It covers a
flat record, a small record with a 128-bit field, a nested block of signed
records and a block whose transactions carry instructions as nested frames,
the way `InstructionBox` does.
Run: `cargo run --release -p norito --example codec_cpu_profile`.

## Codec features

The shipping `node-codec` aggregate includes compression, columnar encoding,
portable SIMD, CRC key hashing, SIMD UTF-8 validation, and deterministic
parallel Stage-1 parsing. GPU compression, platform-specific Stage-1/CRC
backends, and diagnostic features remain explicit because they require
platform helpers or can produce a different compressed representation.

- `columnar`: Enables experimental Norito Column Blocks (NCB) for adaptive columnar encodings used in scan-heavy paths.
- Fallible decode always catches deserializer panics and returns `Error::DecodePanic`; this safety boundary is not feature-selectable.
- `simd-accel`: Enable SIMD-accelerated CRC64 selection when the CPU supports it (deterministic; same output across hardware).
- `json`: Enable the native JSON parser/writer (`norito::json::{to_json, to_json_fast, from_json, from_json_fast}`), typed derives, DOM helpers, and streaming IO adapters.
- `json-std-io`: Add std::io streaming helpers (`norito::json::{to_writer, from_reader}`) on top of the native JSON stack.
- `metal-stage1` and `cuda-stage1` enable optional JSON structural indexing
  on Apple silicon and CUDA hosts respectively.
- `metal-crc64` and `cuda-crc64` enable optional GPU checksums.
- `codec-gpu-metal` and `codec-gpu-cuda` enable both operations for one
  backend. `codec-gpu` enables both backends.
- `stage1-validate` compares SIMD and GPU indexes with the scalar reference
  for inputs up to 256 KiB in debug builds and uses the reference on mismatch.

## V1 layout selection

Norito uses explicit header flags for layout selection. Header-framed helpers
validate the header (major/minor) and apply the header flag byte as the
authoritative layout selection; unknown bits are rejected. Bare decoders
(`codec::Decode`) are internal-only for hashing/bench scenarios and always use
the v1 default layout (`COMPACT_LEN`, `0x02`) with no heuristics. Use
`norito::core::DecodeFlagsGuard::enter(0)` only when encoding or decoding
the explicit fixed-width V1 length-prefix layout.

Decoding details:
- `from_compressed_bytes` returns an owning `ArchivedBox<T>` so archived payload
  bytes remain valid for the lifetime of the wrapper. It enforces the header
  length during decompression and rejects overlong outputs.
- `ArchiveView::decode` enforces the header schema hash; use
  `ArchiveView::decode_unchecked` only for raw inspection tools. Every
  `ArchiveView` decode method installs payload-derived sequence, allocation,
  field-size, and nesting limits.

## Adaptive Acceleration (CPU/GPU) and Layout

Norito auto-detects available hardware and applies heuristics to pick the best
path while keeping outputs deterministic:

- `to_bytes_auto(&T) -> Vec<u8>`: adaptively selects compression (None/CPU zstd/GPU zstd)
  based on payload size and hardware availability. After a compression attempt,
  it emits zstd only if the complete frame is smaller, counting plain-frame padding. Layout flags remain the
  compact v1 default (`COMPACT_LEN`, `0x02`) unless explicitly set and framed
  by the caller.
- `norito::to_storage_bytes(&value)?` writes one dense, self-contained archive
  for point reads. Read it with `norito::decode_from_bytes::<T>(&record)?`.
  Each frame includes its layout, schema and checksum. Compression-enabled
  builds try level-6 CPU zstd and keep the plain payload when it costs less
  or the same.
- For indexed block exports, pass the original signed wires to
  `norito::wire_archive::write`. Open the file with
  `norito::wire_archive::WireArchive::open` and use
  `read(ordinal, max_wire_len)` to retrieve the exact bytes. A lookup reads
  one record. On a cache miss it also reads the record's dictionary and,
  when needed, the archive's first dictionary. Each is at most 88 KiB.
  Up to 64 neighboring records can share that prefix. The writer uses a
  shared dictionary when it saves more bytes than separate 16-record group
  dictionaries, counting the stored dictionaries in both totals. The reader
  caches up to 2 MiB of decoded prefixes. The writer sizes its largest
  dictionary so archives of up to 36 windows (2,304 blocks) fit in that cache.
  The compression-enabled `iroha_data_model` example `block_archive` measures
  sizes and single-block reads on directories of captured wires.
  To favor typed reads, archive the complete frames from
  `encode_canonical_with_layout(&block, WireLayout::Dense)`, read the selected
  frame with `decode_from_bytes::<SignedBlock>`, and use `encode_wire()` when
  the caller requests signed wire. The example checks restored wire equality.

  On 13,941 committed blocks from 76 local banking and Mochi runs, the same
  100 chain-local archives fell from 35,788,515 to **34,517,540 bytes**,
  including dictionaries, indexes and footers. Every restored wire matched
  its capture-time SHA-256 across 257,490,679 signed bytes.

  The writer packs runs of length-one byte fields and lowercase hexadecimal
  digits before dictionary training and compression. Windows where a majority
  of records benefit use independent dictionaries. On this corpus a fresh
  reader needs at most one dictionary and the requested record. The
  `RecordDirectoryV1` index carries the original wire length for packed
  records. Reads enforce that length limit and verify the restored wire's
  checksum. Regenerate indexed exports from their original signed wires
  when adopting this layout.

  Reproduce the signed-wire and dense-frame comparison on the three-block
  fixture with
  `cargo run --release -p iroha_data_model --features norito/node-codec --example block_archive -- fixtures/core/first_release_history`.
- Headerless (bare) codec: `norito::codec::encode_adaptive(&T) -> Vec<u8>` and
  `norito::codec::decode_adaptive::<T>(&[u8])` use the compact sequential v1
  layout (`flags = 0x02`). Use `encode_with_header_flags` and
  `norito::core::frame_bare_with_header_flags` when you must preserve explicit
  layout flags alongside bare payloads.
- CPU SIMD: CRC64 uses CLMUL (x86_64) or PMULL (aarch64) when available; JSON string escaping uses AVX2/NEON fast paths when supported, with safe scalar fallbacks.
- For payloads of at least 192 KiB, `hardware_crc64` tries the enabled GPU
  helpers, preferring Metal. Discovery runs once. A helper must pass startup
  checks against portable CRC64-XZ. Norito checks its first four successful
  results and every 257th result. A mismatch switches this and all later
  calls to CPU. A helper error uses CPU for that call alone.
- With `gpu-compression`, Norito tries GPU encoding for payloads of at least
  16 MiB when policy permits. Only a qualifying write or an explicit
  availability check initializes the helper. Reading a compressed archive
  uses a bounded CPU decoder and requires exactly one frame of the declared
  length with the correct CRC64.
  - Apple silicon builds link `gpuzstd_metal` directly. Other supported
    targets load the dedicated CUDA helper built by `cargo build -p gpuzstd_cuda`.
    Detection requires a working helper and does not invoke `nvidia-smi`.
  - Unix searches for `libgpuzstd_cuda.so` beside the executable, in its
    parent and nearby library directories, then via the system loader.
    Intel macOS also searches for `libgpuzstd_cuda.dylib`. Windows uses
    `SetDefaultDllDirectories` and `LoadLibraryExW` with
    `LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`.
    Place a trusted `gpuzstd_cuda.dll` beside the executable, in
    `%SystemRoot%\System32`, or in a directory added via `AddDllDirectory`.
  - Metal and CUDA find matches and generate sequences on the device. The
    shared `gpuzstd_codec` checks them against the input and assembles the
    frame on the host. Both plugins expose a capacity-bounded CPU decoder
    for one dictionary-free frame.
  - Registration tests both plugin operations against the CPU implementation.
    Norito checks the first four successful encodes and every 257th thereafter
    by decoding the frame and comparing the original payload. A mismatch
    disables the helper. Unavailable hardware and encoding failures fall
    back to CPU compression.
- Metal and CUDA Stage-1 helpers identify quotes, backslashes and punctuation
  on the GPU. The host uses those masks to determine string boundaries.
- Heuristics (defaults): skip compression for payloads < 256 bytes; prefer GPU for >= 16 MiB; use zstd level 1 for 256 bytes-32 KiB and level 3 for larger CPU payloads. The GPU cutoff is intentionally above the current CUDA benchmark window because the 2026-04-25 RTX 3080 Laptop/WSL run showed CUDA zstd slower than CPU through 8 MiB.

Determinism: CRC64 and JSON Stage-1 accelerated paths produce bit-for-bit identical results to their portable counterparts. GPU zstd helpers emit single standard zstd frames that decode to identical payload bytes; compressed frame bytes may differ from the CPU zstd encoder because match finding is backend-specific. Do not use public Norito compressed bytes as consensus-canonical hash/signature input unless the callsite explicitly fixes its own compression implementation, as the query projection DA path does with `zstd::bulk::compress`. Hardware differences only affect performance and compressed representation, never decoded content.

## Header Format

Every Norito payload begins with a compact header followed by the archived payload bytes. The header layout is:

- magic: 4 bytes, ASCII `NRT0`
- version: 1 byte major, 1 byte minor (current: 0.0; v1 minor is fixed to 0x00)
- schema_hash: 16 bytes (fixed digest of the declared `NoritoSchema` root identity)
- compression: 1 byte (`0 = None`, `1 = Zstd`)
- length: 8 bytes little-endian (uncompressed payload length in bytes)
- checksum: 8 bytes little-endian (CRC64-XZ of the uncompressed payload)
- flags: 1 byte (feature/layout flags)

Header size is 40 bytes. After header validation, decoders verify the checksum and reconstruct the value.

## Decode Flags and Feature Bits

The trailing header byte encodes feature/layout flags for the payload and is applied to the decoder context for the duration of decoding.

- `COMPACT_LEN (0x02)`: Per-value length prefixes (fields, string-like values, element payloads, blobs) are varint-encoded instead of fixed `u64` prefixes.
- Every other bit (`0x01`, `0x04`, `0x08`, `0x10`, `0x20`, `0x40`, `0x80`) is reserved and rejected.

Sequences are `[len:u64]` followed by one `[len][payload]` entry per element
(`Vec<u8>` is `[len:u64][raw bytes]`). Derived records encode each field as
`[len][payload]` in declaration order.

Flags are set explicitly by the encoder and recorded in the header. The
default v1 helpers (`to_bytes`, `to_compressed_bytes`, `to_bytes_auto`) emit
`flags = 0x02` (`COMPACT_LEN`) unless you opt into the fixed-width layout
(`flags = 0x00`) and frame those bytes with the corresponding header flags. The
minor version remains `0x00`; the header flag byte advertises compact length
prefixes.

Every length-framed field is bounded by its active payload context. A nested
decoder cannot widen that context to an outer/root frame, and enum fields cannot
consume sibling bytes beyond their declared length.

Flag scoping: `COMPACT_LEN` affects per-value length prefixes only; sequence and
map entry counts stay fixed `u64`.

## Error Mapping

Decode helpers return structured errors instead of panicking in common malformed cases:

- `InvalidMagic`, `UnsupportedVersion`, `UnsupportedCompression` — header validation
- `LengthMismatch` — premature EOF or inconsistent length accounting
- `ChecksumMismatch` — CRC64 does not match payload
- `SchemaMismatch` — schema hash differs from the expected type
- `NestingDepthExceeded` — a recursive owned value exceeds the deterministic 32-level codec bound
- `InvalidUtf8`, `InvalidTag`, `InvalidNonZero` — malformed value encodings
- `DecodePanic` — panics inside `try_deserialize` are caught and mapped to this error

Top-level helpers validate the header and checksum and scope decode flags before
reconstructing the value. `decode_from_bytes` also installs a resource budget
derived from the complete frame length. Use `decode_from_bytes_with_limits` for
narrower schema limits or a larger finite budget for trusted high-compression
data. Untrusted streaming readers must use `decode_from_reader_with_limits`
because a generic reader does not expose the complete encoded frame length from
which to derive the byte-slice default.

## CRC64-XZ (ECMA-182)

Norito computes a CRC64-XZ checksum of each payload using the ECMA-182
polynomial `0x42F0_E1EB_A9EA_3693` in reflected form with init/xor all ones.
The implementation lives in `norito::core::simd_crc64`; every entry point
returns identical values on all platforms.

- Portable path: slicing-by-16 table updates over the reflected polynomial,
  with tables built at compile time. `norito::crc64_fallback` always uses it
  and is the reference that accelerated paths are checked against.
- x86_64: with the `simd-accel` feature, folds 128-byte blocks with PCLMULQDQ
  (carry-less multiply) in eight 16-byte lanes and finishes with a Barrett
  reduction. It requires `pclmulqdq`, `sse2` and `sse4.1`, detected at runtime.
- aarch64: the same kernel with PMULL, detected at runtime via
  `std::arch::is_aarch64_feature_detected!("pmull")`.
- Selection: the accelerated kernel is used only after a startup parity check
  against the portable tables (including unaligned heads, tails and a
  non-initial register); otherwise the tables are used.
- API: `norito::hardware_crc64` chooses the best implementation at runtime
  (including the optional GPU helpers), `norito::core::Crc64Digest` is the
  streaming form, and `norito::core::simd_crc64::crc64_update` extends a
  finished checksum. For explicit variants, `norito::core::crc64_sse42` and
  `norito::core::crc64_neon` are exported on compatible targets.

Parity tests in `crates/norito/tests` ensure the accelerated paths exactly
match the fallback across random windows and known vectors.

Tip: to force-enable the intrinsics locally when benchmarking, pass
`RUSTFLAGS`, for example:

```bash
# x86_64
RUSTFLAGS='-C target-feature=+sse4.2,+pclmulqdq' cargo bench -p norito -- benches::bench_crc64
# aarch64
RUSTFLAGS='-C target-feature=+neon,+aes' cargo bench -p norito -- benches::bench_crc64
```


## Parity Tests and Benches

From the workspace root, run `python3 scripts/check_norito_codec_contracts.py`
to check layout selection, frame writing and derive code. Run
`python3 scripts/tests/norito_codec_contracts_test.py` to verify that the
checker rejects incorrect changes. Use `cargo test -p norito` for wire
fixtures, round trips and allocation checks.

- Parity tests: see `crates/norito/tests/crc64.rs` and `crates/norito/tests/crc64_prop.rs`.
  Run with `cargo test -p norito`.

- Benchmarks: `crates/norito/benches/crc64.rs` via `cargo bench -p norito -- benches::bench_crc64`.

  - Run portable: `cargo test -p norito`
  - x86_64 CLMUL: `RUSTFLAGS='-C target-feature=+sse4.2,+pclmulqdq' cargo test -p norito`
  - aarch64 PMULL: `RUSTFLAGS='-C target-feature=+neon,+aes' cargo test -p norito`

- Benchmarks: `crates/norito/benches/crc64.rs`
  - x86_64: `RUSTFLAGS='-C target-feature=+sse4.2,+pclmulqdq' cargo bench -p norito -- benches::bench_crc64`
  - aarch64: `RUSTFLAGS='-C target-feature=+neon,+aes' cargo bench -p norito -- benches::bench_crc64`

Benches produce an optional size/throughput summary when `NORITO_BENCH_SUMMARY=1` is set. For example:

```
NORITO_BENCH_SUMMARY=1 cargo bench -p norito --features bench-internal --bench codec
```

This writes a machine-readable summary to `crates/norito/benches/artifacts/size_summary.json` for Norito headered and compressed payloads.

## JSON Helpers and Benchmarks

With the `json` feature enabled, Norito exposes native typed helpers:

```rust
use norito::json::{self, json};

#[derive(
    Debug,
    PartialEq,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::derive::FastJson,
    norito::derive::FastJsonWrite,
)]
struct S { a: u32, b: String }

let value = S { a: 1, b: "x".into() };
let compact = json::to_json(&value)?;
let fast = json::to_json_fast(&value)?;
assert_eq!(compact, fast);

let parsed: S = json::from_json(&compact)?;
assert_eq!(value, parsed);

let dom = json::to_value(&value)?;
assert_eq!(dom["a"].as_u64(), Some(1));

// RawValue usage (zero-copy view as JSON text)
use norito::json::value::{to_raw_value, RawValue};
let val = json!({"k":[1,2,3], "s":"t"});
let raw: Box<RawValue> = to_raw_value(&val)?;
let val_back = json::parse_value(raw.get())?;
assert_eq!(val, val_back);

// std::io helpers
use std::io::Cursor;
let mut buf = Vec::new();
json::to_writer_pretty(&mut buf, &value)?;
let parsed_pretty: S = json::from_reader(Cursor::new(&buf))?;
assert_eq!(value, parsed_pretty);
```

JSON object derives ignore unknown fields by default. Protocol and API
boundaries that require a closed object schema can opt in explicitly:

```rust
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ClosedRequest {
    version: u8,
    payload: ClosedPayload,
}

#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ClosedPayload {
    value: u32,
}
```

The option is supported on structs with named fields and on tagged enums. It
rejects unknown enum-envelope keys, unknown fields in named variant payloads,
and keys left unclaimed by a flattened field. Strictness is intentionally
opt-in per type, so every nested closed-schema type must also use the option.
Norito's `from_slice`/`from_str` JSON helpers reject duplicate object keys at
every depth before typed deserialization; tagged-enum `tag` and `content`
duplicates are also rejected by the direct parser path. Recursive typed
`Box<T>` values are limited to 32 levels. Typed `from_str`/`from_slice`
decoding operates directly and does not allocate an intermediate JSON tree.
Explicit dynamic JSON `Value` parsing has a 33-level structural ceiling,
so hostile input cannot recurse without bound during construction or drop.

## Telemetry (adaptive encoders and compression)

Norito exposes lightweight counters for columnar layout decisions and compression choices.

- `norito::telemetry::columnar`: small-N two-pass AoS vs NCB choices and rank caches
- `norito::telemetry::compression`: headered compression
  (`core::to_bytes_auto`, `to_storage_bytes` and `to_compressed_bytes`)

Each module has `snapshot()`, `reset()`, `json_value()` and `delta_json(prev, curr)`.
`norito::telemetry` itself exports both sets together (`snapshot_json_value`,
`snapshot_json_string`, `snapshot_delta_json`, `reset_all`).

The `adaptive-telemetry` feature adds time counters, and `adaptive-telemetry-log`
also logs each two-pass decision.

Example to print a snapshot:

```
cargo run -p norito --example telemetry_dump
```

With per-pass timings in snapshots and decision logs:

```
cargo run -p norito --example telemetry_dump --features adaptive-telemetry,adaptive-telemetry-log
```

Benchmarks comparing Norito JSON encode/decode strategies live in
`benches/json.rs`. Run:

```
cargo bench -p norito --features json --bench json
```


### Typed JSON Fast Path

For hot typed decoding paths, Norito provides a structural‑tape powered fast path that avoids building a DOM and minimizes string work.

- Derive `FastJson` on structs with named fields, and `FastJsonWrite` on any type. `JsonDeserialize` provides the fast-path reader for enums and tuple structs.
- Decode with `norito::json::from_json_fast::<T>(input)` and encode with `T::write_json(&mut String)` or the `JsonSerialize` bridge.
- `TapeWalker::read_field_hash()` hashes the decoded key and consumes the colon. Generated code confirms each hash hit with `last_key_matches()`, so colliding fields remain distinct and escaped spellings select the same field. `last_key()` retains the original spelling for diagnostics.
- Each field's storage also tracks whether the field occurred, including explicit `null`. The decoder rejects duplicate known fields, missing or trailing separators, and fractional or exponent suffixes on integers.

Example:

```rust
use norito::json::{from_json_fast, JsonSerialize};

#[derive(norito::derive::FastJson, norito::derive::FastJsonWrite, norito::derive::JsonDeserialize, PartialEq, Debug)]
#[norito(no_fast_from_json)]
struct Item { id: u64, name: String, tags: Vec<String> }

let input = r#"{"id":7,"name":"alice","tags":["a","b"]}"#;
let v: Item = from_json_fast(input)?; // fast typed decode

let mut out = String::new();
JsonSerialize::json_serialize(&v, &mut out); // fast typed encode
assert_eq!(out, input);
```

Both compile-time and runtime key hashes use decoded UTF-8 bytes. The default
`node-codec` feature selects CRC32C via `crc-key-hash`, with identical results
from software and hardware. Builds without `crc-key-hash` use FNV-1a.


### Reader & Tokens (zero-copy)

`Reader` scans the input directly with a bounded stack of closing delimiters.
String and number tokens borrow their original spelling, including escapes.
The iterator stops after its first error. Use a typed decoder or `from_str`
for full document validation. Use `unescape_json_string` for owned string text.

```rust
use norito::json::{Reader, Token, unescape_json_string};

let input = r#"{"name":"al\u0069ce","tags":["a","b"]}"#;
let mut rdr = Reader::new(input);
while let Some(tok) = rdr.next().unwrap() {
    match tok {
        Token::KeyBorrowed(k) => {
            let key = unescape_json_string(k).unwrap();
            assert!(matches!(key.as_str(), "name" | "tags"));
        }
        Token::StringBorrowed(s) => {
            let val = unescape_json_string(s).unwrap();
            assert!(matches!(val.as_str(), "alice" | "a" | "b"));
        }
        _ => {}
    }
}
```

#### Supported Escapes

Norito’s JSON string handling supports the standard escape sequences and validates them when parsing/unescaping:

- `\"` — double quote
- `\\` — backslash
- `\/` — forward slash
- `\b` — backspace (U+0008)
- `\f` — form feed (U+000C)
- `\n` — line feed (U+000A)
- `\r` — carriage return (U+000D)
- `\t` — tab (U+0009)
- `\uXXXX` — 4‑hex‑digit Unicode code unit
  - Surrogate pairs are supported: a high surrogate `\uD800..\uDBFF` must be immediately followed by a low surrogate `\uDC00..\uDFFF`, and are combined to a single Unicode scalar.

Error cases returned by the helpers include invalid hex digits, unexpected low surrogates, missing low surrogates after a high surrogate, and control characters (`< 0x20`) appearing unescaped.

### Stage‑1 Backend Selection (JSON)

`norito::json::build_struct_index` scans inputs under 4 KiB on the CPU using
the scalar implementation. For larger inputs it tries the enabled paths in order.

1. Parallel indexing for inputs of at least 1 MiB by default. Workers borrow
   the input. Chunks grow to cover the full document within the worker limit.
2. Compile-time NEON on aarch64 with `simd-accel`, or AVX2 on x86_64.
3. GPU indexing for inputs of at least 192 KiB, with Metal tried before CUDA.
4. Runtime-detected AVX2 or NEON, then the scalar scanner.

GPU registration compares offsets with the scalar scanner. Every SIMD and
GPU index is checked for ordered, in-bounds offsets pointing to quotes or
structural punctuation. Invalid indexes are rebuilt with the scalar scanner.
`norito::json::reset_stage1_backends()` releases the loaded JSON helpers and
clears cached discovery failures. The next eligible call checks again.

### Typed Auto Fast‑Path

Use `from_json_auto::<T>(input)` to automatically choose between the generic typed parser and the structural‑tape fast path:

```rust
use norito::json::from_json_auto;

#[derive(norito::derive::FastJson, norito::derive::FastJsonWrite, PartialEq, Debug)]
struct Item { id: u64, name: String, flag: bool }

// Provide the generic typed parser for fallback on small inputs
impl norito::json::JsonDeserialize for Item {
    fn json_deserialize(p: &mut norito::json::Parser<'_>) -> Result<Self, norito::Error> {
        // ... parse fields using the small typed Parser ...
        # let _ = p; unimplemented!()
    }
}

let s = r#"{"id":7,"name":"alice","flag":true}"#;
let item: Item = from_json_auto(s)?;
```

Current behavior:
- For small inputs (<= 256 bytes): prefers the generic typed parser to avoid tape overhead.
- For larger inputs: uses the `FastFromJson` structural‑tape path.

Note: This initial API requires `T` to implement both `FastFromJson` and `JsonDeserialize` to keep the selection stable on stable Rust without specialization.

### Accelerator Troubleshooting

Build `jsonstage1_metal` or `jsonstage1_cuda` and put the trusted library beside
the executable or in `../lib` relative to its directory. Use
`libjsonstage1_metal.dylib` on Apple silicon, `libjsonstage1_cuda.so` on Linux
or `jsonstage1_cuda.dll` on Windows. On macOS the CUDA loader tries
`.dylib` before `.so`. CRC64 checks for a dedicated `norito_crc64_metal` or
`norito_crc64_cuda` library before the corresponding JSON library. Restart the
process to repeat CRC64 discovery.

- In debug builds, `NORITO_TRACE=1` reports Stage-1 selections. The debug and
  test overrides `NORITO_STAGE1_GPU_MIN_BYTES`, `NORITO_PAR_STAGE1_MIN` and
  `NORITO_GPU_CRC64_MIN_BYTES` set cutoffs in bytes. `NORITO_CRC64_GPU_LIB`
  selects a trusted CRC64 library for testing. Set these before first use.
- To require CUDA in the corresponding tests, set `GPUZSTD_CUDA_REQUIRE=1`,
  `JSONSTAGE1_CUDA_REQUIRE=1` or `NORITO_CRC64_CUDA_REQUIRE=1`.

## Encoded Length Hints

Norito derives now implement an optional `encoded_len_hint(&self) -> Option<usize>` method:

- Purpose: allow the encoder to pre‑reserve buffer capacity, reducing reallocations and copies during serialization.
- Behavior: hints are exact or tight upper bounds when cheap to compute; returning `None` lets the encoder fall back to a conservative default.
- Coverage: built‑in primitives and common containers return accurate hints; derive code sums field hints plus their per-field length prefixes.
- Usage: automatic — `to_bytes()` calls `encoded_len_hint()` internally; no user action required.

## Exact Encoded Length

`SerializePayload` owns bare serialization and the `encoded_len_exact(&self) -> Option<usize>` sizing hint. `NoritoSerialize` adds the typed frame contract. Erased writers accept `dyn SerializePayload`; borrowed field adapters can derive `SerializePayload` without acquiring a frame identity. Framed encoders require `NoritoSerialize`:

- Returns the precise number of bytes that `serialize()` will write for the value (payload only).
- Implemented for primitives, strings/`&str`/`Box<str>`, `Option<T>`, `Result<T,E>`, arrays `[T; N]`, and `Vec<T>`, and is derived for structs/enums by summing field exact sizes plus their per‑field length prefixes.
- `to_bytes()` and `to_compressed_bytes()` now prefer `encoded_len_exact()` and fall back to `encoded_len_hint()` when unavailable, improving buffer preallocation and reducing copies.

## Exact Slice Decoding

For hot paths that already hold a complete bare payload in memory, use
`norito::codec::decode_exact_from_slice::<T>(&bytes)` when `T` implements
`for<'de> DeserializePayload<'de> + for<'de> DecodeFromSlice<'de>`.

- It avoids the `Read::read_to_end` copy used by the generic streaming
  `Decode` facade.
- It rejects truncated and trailing data through the type's exact
  `DecodeFromSlice` implementation.
- It uses the compact v1 default layout flags for headerless payloads, matching
  `codec::encode_adaptive`/`Encode` (`COMPACT_LEN`, `0x02`).
