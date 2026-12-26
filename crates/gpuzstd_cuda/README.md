# GPU Zstd backend ownership

The CUDA and Metal plugins each retain the `gpu_zstd_compress` and
`gpu_zstd_decompress` C exports in their separate shared libraries. Both use
`gpuzstd_codec` for sequence validation, frame assembly and bounded decoding
through the workspace Zstd library. Each backend owns its device implementation
and C exports. Metal re-exports the Rust codec modules and sequence type.

The plugins accept one self-contained frame. A short output buffer returns
`RC_NO_SPACE`. Invalid frames, trailing bytes and nonzero dictionary IDs return
`RC_ZSTD`. The Rust decoder reports `InvalidInput` for malformed frames and
`Unsupported` for required dictionaries. `decode_frame_with_limit` also reports
`Capacity` if the output exceeds the supplied limit.

Build both packages in one Cargo invocation to exercise workspace feature
unification with Metal's default `c-abi` feature enabled.

```sh
scripts/cargo_fast.sh -- test --locked -p gpuzstd_codec -p gpuzstd_metal -p gpuzstd_cuda
scripts/cargo_fast.sh -- build --locked -p gpuzstd_metal -p gpuzstd_cuda --message-format=json > /tmp/gpuzstd-artifacts.json
python3 crates/gpuzstd_cuda/tests/verify_workspace_artifacts.py /tmp/gpuzstd-artifacts.json
```

On a host built without CUDA kernels, append `--cuda-unavailable` to the Python
command. The checker skips the script's `[cargo-fast]` lines, uses the exact
artifacts reported by Cargo, verifies both plugins' exports and raw and
compressed frame decoding, checks that failures leave the output buffer and its
length intact, and rejects Metal symbols or framework imports in the CUDA
artifact. Its archive check catches a dependency on Metal even when the linker
discards a duplicate definition. Symbol inspection currently supports macOS and
Linux and requires their native `nm` (plus `otool` on macOS). Load the plugins
separately because they export the same C symbols.

Existing portable codec tests now run under `gpuzstd_codec`. Metal's hardware
parity tests consume that crate's `test-fixtures` CPU references. Real-device
qualification remains the separate check described in
[`gpuzstd_cuda_pipeline.md`](../../specs/gpuzstd_cuda_pipeline.md).
