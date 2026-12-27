# GPU Zstd (Metal) Pipeline

Metal finds matches and emits sequences. The host-side `gpuzstd_codec` crate
assembles a deterministic standard Zstd frame for a given sequence stream.
The Metal Huffman and FSE kernels run in hardware parity tests. Both native
plugins use the same standard CPU Zstd decoder.

## Goals

- Emit frames that standard Zstd decoders recover byte for byte.
- Preserve deterministic outputs across hardware, drivers and thread scheduling.
- Check buffer bounds and sequence contents before returning a frame.

## Encoding pipeline (high level)

1. Input staging
   - Partition the input into 32 KiB chunks. The last chunk may be shorter.
2. Match finding and sequence emission
   - Run the same chunk-local scan twice. Count matches plus one literal tail,
     then write each chunk's sequences into its assigned output range.
   - The host checks counts before allocating, verifies that the ranges partition
     the sequence buffer and checks each match against the input bytes.
3. Literal preparation
   - Collect literals referenced by sequences.
   - Build literal histograms and select literal block mode (raw, RLE, or
     Huffman) deterministically.
4. Huffman tables (literals)
   - Resolve equal weights by the smallest symbol in each subtree. Assign
     codes from longest to shortest length and in symbol order within a length.
   - Store direct weights in pairs, omitting the final weight inferred by Zstd.
     Use raw literals when the table exceeds the direct representation or
     the table and encoded bytes together would be as large as the literals.
5. FSE tables (LL/ML/OF)
   - Build each default encoding table once. Only the GPU parity tests construct
     inverse tables for the standalone FSE fixture.
6. Bitstream writer
   - Pack literal and sequence codes LSB-first with the same writer.
   - End each Zstd bitstream with a set bit and zero padding to the next byte
     boundary. The FSE parity fixture uses an explicit bit count instead.
   - Mask values to declared bit widths and enforce capacity checks.
7. Block and frame assembly
   - Emit block headers (type, size, last-block flag).
   - Serialize literals and sequences into compressed blocks.
   - Emit standard zstd frame headers and optional checksums.

## Decoding and buffer ownership

The Rust API and both plugins require one standard, dictionary-free frame.
The shared decoder checks the frame boundary and uses the workspace Zstd
library to decompress and verify any checksum. A plugin reads at most one
byte past the supplied capacity to detect overflow. It copies the result and
updates the output length only after success.

Metal caches the library and immutable compute pipelines for the active device.
Each dispatch owns its queue, command buffer and input and output buffers.
A pipeline compilation failure on a present device is a codec error, so the
hardware tests cannot mistake it for a missing GPU.

## Validation

- CPU golden vectors for the bitstream writer/reader.
- Corpus parity tests comparing GPU and CPU outputs.
- [Frame contract tests](../crates/gpuzstd_codec/tests/frame_contract.rs) cover
  malformed frames, literal header boundaries and output limits.
- Metal re-exports the public Rust codec modules and sequence type. The
  [co-built plugin regression](../crates/gpuzstd_cuda/README.md) checks that
  enabling both backend packages preserves separate C exports and device code.

## Benchmarking

Run `cargo test -p gpuzstd_metal gpu_vs_cpu_benchmark -- --ignored --nocapture` to
compare CPU vs GPU encode latency across payload sizes. The test skips on hosts
without a Metal-capable device; capture the output alongside hardware details
when adjusting the GPU offload thresholds. Norito enforces the same cutoff in
`gpu_zstd::encode_all`, so direct callers match the heuristic gate.
