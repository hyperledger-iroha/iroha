# GPU Zstd (CUDA) Pipeline

This document describes the deterministic CUDA helper used by Norito for zstd
compression on non-Apple GPU hosts. The helper exports the same C ABI as the
Metal helper:

- `gpu_zstd_compress(src_ptr, src_len, level, dst_ptr, dst_len)`
- `gpu_zstd_decompress(src_ptr, src_len, dst_ptr, dst_len)`

## Goals

- Use CUDA for the expensive match-finding and sequence-generation pass.
- Emit standard zstd frames that CPU zstd decoders can read.
- Keep encoded bytes deterministic for the same input and helper build.
- Report `gpu_unavailable` when CUDA kernels are not built or no CUDA device is
  present, so Norito falls back to the CPU backend honestly.
- Never perform CPU zstd encoding inside `gpuzstd_cuda`; CUDA or frame assembly
  failures are reported to Norito so fallback happens outside the helper.

## Encoding Pipeline

1. The Rust helper partitions input into fixed 32 KiB chunks.
2. `gpuzstd_cuda_count_sequences` stages the input through pinned host memory,
   copies it to device memory on a non-blocking stream, and launches one
   deterministic scanner per chunk to count zstd sequences.
3. The shared host code bounds each device count by the chunk length and
   minimum match size, then computes disjoint output offsets.
4. `gpuzstd_cuda_write_sequences` launches the same scanner and writes
   `(literal length, match length, offset)` records into a device sequence
   buffer, then copies them back to pinned host memory after a bounded event
   wait.
5. The shared `gpuzstd_codec` crate verifies the sequence ranges and matches
   against the input, then assembles the literal, sequence, block and frame
   sections. It owns no device code or plugin C exports. The CUDA plugin can
   link it without importing Metal.

The CUDA kernels do not use atomics or scheduling-dependent reductions for
output bytes. Each chunk owns its hash table and sequence range, so launch order
does not affect the emitted stream.

Norito's automatic GPU zstd cutoff defaults to 16 MiB. The 2026-04-25 CUDA
benchmark on an RTX 3080 Laptop GPU under WSL showed the CUDA helper slower than
CPU zstd through 8 MiB, so the default cutoff stays above that measured range
until broader data justifies lowering it.

Norito attempts to load the CUDA helper directly and relies on the helper
self-test to prove CUDA availability; it does not require `nvidia-smi` to be in
`PATH`.

## Decoding Pipeline

Both plugins use the standard CPU Zstd decoder in `gpuzstd_codec`. It accepts
one dictionary-free frame and checks the output against the caller's capacity
before copying any bytes. Only a successful CUDA compression self-test can
register the CUDA backend with Norito.

## JSON Stage-1 CUDA Helper

`jsonstage1_cuda` now builds CUDA kernels by default when `nvcc` is available.
The helper classifies structural characters, quotes, and backslashes into
32-byte masks on the GPU. The host finalizer then applies quote/backslash parity
across block boundaries and emits the structural offset tape. If CUDA kernels
are not built or a CUDA device is not present, the helper returns
`gpu_unavailable`; Norito's scalar/SIMD Stage-1 path remains the fallback.

The same helper also exposes `norito_crc64_cuda`, which computes CRC64-XZ using
CUDA chunk kernels and host-side GF(2) combination. CRC64 returns unavailable
instead of silently doing CPU work when CUDA cannot run.

## Validation

Focused checks:

- `cargo test -p gpuzstd_codec -p gpuzstd_metal -p gpuzstd_cuda`
- [Co-built plugin export and backend-ownership regression](../crates/gpuzstd_cuda/README.md)
- `cargo test -p gpuzstd_cuda`
- `cargo test -p jsonstage1_cuda`
- `cargo test -p norito gpu_zstd --features gpu-compression`
- `cargo test -p norito stage1_helper --features cuda-stage1,stage1-validate`

CUDA-host checks that fail instead of skipping if kernels or devices are
missing:

- `GPUZSTD_CUDA_REQUIRE=1 cargo test -p gpuzstd_cuda --features cuda-kernel -- --nocapture`
- `JSONSTAGE1_CUDA_REQUIRE=1 cargo test -p jsonstage1_cuda --features cuda-kernel -- --nocapture`
- `GPUZSTD_CUDA_REQUIRE=1 cargo test -p norito required_cuda_backend_is_registered_when_requested --features gpu-compression -- --nocapture`
- `JSONSTAGE1_CUDA_REQUIRE=1 cargo test -p norito cuda_stage1_backend_matches_scalar_when_required_or_available --features cuda-stage1,stage1-validate -- --nocapture`

On hosts without `nvcc`, the helper crates compile without CUDA kernels and the
CUDA-only assertions skip after observing `gpu_unavailable`. On CUDA hosts, the
same tests exercise the kernels and compare decoded payloads or Stage-1 tapes
against the CPU references.
