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
`#[norito(rename = "other")]`.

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
  columnar encoding of 4,096 rows with short repeated, long repeated or unique names.
- `cargo bench -p iroha_data_model --features norito/node-codec --bench chain_wire -- history_archive`
  prints compressed archive sizes and measures adaptive encoding for the signed RPC
  transactions, the pinned three-block history, and the archived Taira genesis.
  The benchmark also measures batching records into an ordinary Norito vector and
  checks each restored record against its original versioned wire. A batch is
  read as a unit. Kura persists the canonical `SignedBlockWire` for each block.
  The `_storage_encode` cases measure individually encoded dense storage frames.
  The `_storage_read` and `_individual_read` cases each decode one record per
  iteration from the storage and adaptive frames respectively.
  The same benchmark accepts the filters `rpc_versioned_decode` and
  `taira_genesis_wire_decode` for end-to-end canonical decoding.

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
- `metal-stage1`: Enable experimental Metal Stage‑1 JSON structural indexer (macOS/aarch64 only). Norito falls back to scalar if the helper reports unavailable or fails validation.
- `metal-stage2`: Enable experimental Metal Stage‑2 classifier (macOS/aarch64 only). Annotates the structural tape with cached character kinds via the optional `libjsonstage2_metal.dylib` helper and falls back to scalar metadata when unavailable.
- `cuda-stage1`: Enable experimental CUDA Stage‑1 JSON structural indexer (attempts to load on Windows/macOS/Linux). Norito falls back to scalar if the helper reports unavailable or fails validation.
- `metal-crc64` / `cuda-crc64`: Offload CRC64 to Metal/CUDA when payloads exceed the GPU cutoff (default 192 KiB, override with `NORITO_GPU_CRC64_MIN_BYTES`), falling back to SIMD/CPU deterministically.
- `stage1-validate`: Debug-only validator for Stage‑1 accelerated backends. When enabled in debug builds, compares accelerated tapes against the scalar reference for inputs up to 256 KiB and falls back on mismatch. Adds a small overhead in debug builds only.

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
  one record and, on a dictionary cache miss, one prefix of up to 56 KiB.
  Up to 64 neighboring records can share that prefix. The writer uses a
  shared dictionary when it saves more bytes than separate 16-record group
  dictionaries, counting the stored dictionaries in both totals. The reader
  caches up to 2 MiB of decoded prefixes, enough for 36 windows (2,304
  blocks) at the maximum dictionary size.
  The compression-enabled `iroha_data_model` example `block_archive` measures
  sizes and single-block reads on directories of captured wires.
  To favor typed reads, archive the complete frames from
  `encode_canonical_with_layout(&block, WireLayout::Dense)`, read the selected
  frame with `decode_from_bytes::<SignedBlock>`, and use `encode_wire()` when
  the caller requests signed wire. The example checks restored wire equality.

  On 13,941 distinct committed blocks from 76 local four-validator banking
  and Mochi runs, individual storage frames totaled 72,179,209 bytes.
  Indexed signed wires took **39,443,769 bytes**, down from 41,196,970 with
  a 32 KiB window dictionary. The compressed records saved 4,599,691 bytes
  and the dictionaries cost an additional 2,846,490 bytes. Directories
  and footers consumed 458,505 bytes in both exports. The archive files
  occupied 39,981,056 bytes on the benchmark host’s APFS volume. Of the
  258 files, 234 shrank and 24 tied. The release reader returned all
  257,490,679 signed input bytes exactly. An independent decoder using zstd
  1.6.0 matched all 13,941 capture-time SHA-256 hashes. For the 74 Kura
  stores still available, it also compared all 13,810 blocks directly with
  the original bytes in `blocks.data`.

  In a release-to-release comparison of 97,587 shuffled lookups per reader,
  resident single-block reads took 3.13 µs median and 12.63 µs p95, versus
  4.29 and 14.04 µs previously. Opening a resident archive and returning
  its first block took 57.17 µs median, up from 45.33 µs. Two full exports
  reproduced all 258 archives byte for byte. Exporting and verifying the
  corpus used 10.33 CPU seconds on average, versus 8.02 seconds previously.

  On the longest chain (2,153 blocks), 8,612 shuffled reads per release
  reader from one file took 5.33 µs median and 22.33 µs p95 with warm file
  caching, versus 5.29 and 24.67 µs previously. With macOS file caching
  bypassed, the same reads took 147 µs median and 2.97 ms p95, versus
  149 µs and 3.00 ms. Across the same chain’s 34 export files, warm reads
  took 5.92 µs median and 25.83 µs p95, versus 6.63 and 23.83 µs.
  Opening a file with caching bypassed and reading its first requested block
  took 3.89 ms median for the whole chain and 0.71 ms for the split files,
  versus 4.22 and 0.68 ms previously.

  The three-block fixture took 11,279 bytes in standalone frames, 9,095
  as indexed signed wires, and 8,343 as indexed dense frames. Reproduce
  the fixture comparison with
  `cargo run --release -p iroha_data_model --features norito/node-codec --example block_archive -- fixtures/core/first_release_history`.
- Headerless (bare) codec: `norito::codec::encode_adaptive(&T) -> Vec<u8>` and
  `norito::codec::decode_adaptive::<T>(&[u8])` use the compact sequential v1
  layout (`flags = 0x02`). Use `encode_with_header_flags` and
  `norito::core::frame_bare_with_header_flags` when you must preserve explicit
  layout flags alongside bare payloads.
- CPU SIMD: CRC64 uses CLMUL (x86_64) or PMULL (aarch64) when available; JSON string escaping uses AVX2/NEON fast paths when supported, with safe scalar fallbacks.
- GPU CRC64: with `metal-crc64`/`cuda-crc64`, `hardware_crc64` attempts the GPU helper for payloads above the configured cutoff (default 192 KiB via `NORITO_GPU_CRC64_MIN_BYTES`, helper path override via `NORITO_CRC64_GPU_LIB`), then falls back to SIMD/CPU when the helper is unavailable or returns an error. The Metal and CUDA helpers report unavailable or backend errors instead of silently computing CRC64 on the CPU when their GPU backend cannot run.
- GPU compression: with the `gpu-compression` feature, zstd is offloaded to Metal (macOS/aarch64) or CUDA (other platforms) when a backend is present and the payload exceeds the GPU cutoff (defaults to 16 MiB); falls back to CPU otherwise. GPU helper loading is lazy: CPU/SIMD capability detection and daemon startup do not initialize the helper, so the first large compression request performs backend discovery if GPU offload is still allowed. Sampled GPU output must be a single zstd frame, then is CPU-decoded and compared with the original payload before use; a mismatch disables the backend and falls back to CPU compression. On Apple Silicon builds in this workspace, `gpuzstd_metal` is linked as a target dependency and built automatically while compiling `norito`. On Unix/Windows non-macOS paths, the workspace ships a dedicated `gpuzstd_cuda` helper crate, so `cargo build -p gpuzstd_cuda` produces `libgpuzstd_cuda.so` / `gpuzstd_cuda.dll` in-tree; Norito loads only the CUDA-named helper for CUDA mode, and the helper must pass a real compression self-test before the backend is registered. CUDA detection is helper-driven, so Norito does not require `nvidia-smi` before loading the helper. On Windows the loader locks DLL resolution down to `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)` and then calls `LoadLibraryExW`. Place a trusted helper DLL alongside the Norito binaries or in `%SystemRoot%\\System32` (or add an explicit directory via `AddDllDirectory`) so it is picked up by the restricted search path. Failures to load a GPU helper emit a warning on stderr and automatically fall back to the CPU backend.
  - Metal helper behavior: `gpuzstd_metal` runs GPU match-finding/sequence generation and uses the shared `gpuzstd_codec` deterministic zstd frame encoder (Huffman/FSE + frame assembly) on the host; decode uses the shared frame decoder with a CPU zstd fallback for unsupported frames until GPU block decode is wired in. The Rust-only codec owns no backend C exports, so CUDA can share it without linking the Metal implementation.
  - CUDA helper behavior: `gpuzstd_cuda` runs CUDA match-finding/sequence generation and uses the same deterministic zstd frame encoder as the Metal helper. If the CUDA kernels are not built or no CUDA device is present, compression returns `gpu_unavailable` so Norito selects the CPU backend instead of treating a CPU-only helper as GPU acceleration. CUDA or frame-assembly errors are returned to Norito; the CUDA helper does not CPU-encode zstd frames internally.
- Stage‑2 metadata: enabling `metal-stage2` attempts to load `libjsonstage2_metal.dylib` (falling back to scalar metadata if missing) to cache structural character kinds alongside the Stage‑1 tape.
- Stage‑1 GPU threshold: Stage‑1 builders (Metal/CUDA) are gated by a 192 KiB default cutoff to amortize launch overhead; override with `NORITO_STAGE1_GPU_MIN_BYTES`. The Metal and CUDA Stage‑1 helpers classify quotes, backslashes, and structural characters on GPU, finalize the tape with quote-parity handling on the host, report the required tape length on no-space, and report unavailable when their GPU backend cannot run. Scalar/CPU SIMD paths remain the Norito-owned fallback and produce identical tapes.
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

- Columnar adaptive (small-N two-pass AoS vs NCB):
  - Snapshot: `norito::columnar::adaptive_metrics_snapshot()`
  - JSON: `norito::columnar::adaptive_metrics_json_string()` (feature `json`)
  - Optional per-pass times: enable `adaptive-telemetry` feature
  - Optional decision logs: enable `adaptive-telemetry-log` (and `adaptive-telemetry` for times)

- Headered compression (`core::to_bytes_auto` / `to_compressed_bytes`):
  - Snapshot/JSON: `norito::core::{compression_metrics_snapshot, compression_metrics_json_string}`

Example to print snapshots:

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

- Derive `FastJson` and `FastJsonWrite` on your types.
- Decode with `norito::json::from_json_fast::<T>(input)` and encode with `T::write_json(&mut String)` or the `JsonSerialize` bridge.
- Field dispatch uses a precomputed 64‑bit key hash and `TapeWalker::read_key_hash()`; on collision, `last_key()` guards with a constant‑time string check for correctness.

Example:

```rust
use norito::json::{from_json_fast, JsonSerialize};

#[derive(norito::derive::FastJson, norito::derive::FastJsonWrite, PartialEq, Debug)]
struct Item { id: u64, name: String, tags: Vec<String> }

let input = r#"{"id":7,"name":"alice","tags":["a","b"]}"#;
let v: Item = from_json_fast(input)?; // fast typed decode

let mut out = String::new();
JsonSerialize::json_serialize(&v, &mut out); // fast typed encode
```

Enable feature `crc-key-hash` to use CRC32C for key hashing on supported CPUs; a portable software fallback ensures determinism across hardware.


### Reader & Tokens (zero-copy)

Norito includes a lightweight structural tape and a token `Reader` for fast, zero‑copy JSON scanning. It yields tokens that borrow from the input slice. Strings are not unescaped automatically; use the helper below if you need an owned, unescaped string.

```rust
use norito::json::{Reader, Token, unescape_json_string};

let input = r#"{"name":"al\u0069ce","tags":["a","b"]}"#;
let mut rdr = Reader::new(input);
while let Some(tok) = rdr.next().unwrap() {
    match tok {
        Token::KeyBorrowed(k) => {
            let key = unescape_json_string(k).unwrap();
            // use key
        }
        Token::StringBorrowed(s) => {
            let val = unescape_json_string(s).unwrap();
            // use val
        }
        _ => {}
    }
}
```

Key hashing utilities (`read_key_hash`) operate on the logical characters of keys (including `\uXXXX` sequences and surrogate pairs), hashing the resulting UTF‑8 bytes with FNV‑1a for stable map key matching.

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

When building a structural index for JSON (`norito::json::build_struct_index`), Norito opportunistically uses the fastest available backend and falls back to a portable scalar implementation:

- `metal-stage1` (macOS/aarch64): dynamic Metal helper if present.
- `cuda-stage1` (Windows/macOS/Linux): dynamic CUDA helper if present.
- `simd-accel` + `aarch64`: NEON backend (with runtime detection); scalar fallback.
- `x86_64`: AVX2 backend with runtime detection; scalar fallback when AVX2 is not available.
- Scalar reference (always available and used for correctness validation in debug builds when `stage1-validate` is enabled).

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

Debug builds print the selected backend to stderr (e.g., `norito/json: stage1 backend = cuda`). Enable `stage1-validate` to verify accelerated results against scalar for inputs up to 256 KiB in debug builds.

When `stage1-validate` is active in debug builds, Norito emits a one-time banner to stderr indicating that validation is enabled to reduce log noise.

#### Accelerator Troubleshooting

- Make sure the helper library is discoverable by the dynamic loader:
  - The CUDA and Metal stage-1 helpers are built from the sources in
    `crates/norito/accelerators/jsonstage1_cuda` and
    `crates/norito/accelerators/jsonstage1_metal`.
  - Linux: add the folder to `LD_LIBRARY_PATH` (e.g., `export LD_LIBRARY_PATH=$PWD:$LD_LIBRARY_PATH`) and use `libjsonstage1_cuda.so`.
  - macOS: add the folder to `DYLD_LIBRARY_PATH` (e.g., `export DYLD_LIBRARY_PATH=$PWD:$DYLD_LIBRARY_PATH`). CUDA tries `.dylib` first, then `.so`. Metal looks for `libjsonstage1_metal.dylib` and, when `metal-stage2` is enabled, `libjsonstage2_metal.dylib`.
  - Windows: ensure `jsonstage1_cuda.dll` is on `PATH` or alongside the binary.
- In debug builds, Norito prints which backend was selected (e.g., `norito/json: stage1 backend = cuda`). If it always says `scalar`, the helper library likely wasn’t found or declined the input.
- To cross-check accelerator correctness during development, enable validation: `--features stage1-validate` and build with debug assertions (`RUSTFLAGS='-C debug-assertions=yes'`).
- To make CUDA helper tests fail instead of skipping when CUDA is unavailable, set `GPUZSTD_CUDA_REQUIRE=1` for `gpuzstd_cuda` and `JSONSTAGE1_CUDA_REQUIRE=1` for `jsonstage1_cuda`.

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
