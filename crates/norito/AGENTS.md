# AGENTS Instructions

These guidelines apply to the `crates/norito` crate (Iroha serialization codec).

## Overview
- Norito defines canonical serialization for Iroha types.
- Determinism and stable wire layout are critical.

## Development workflow
- Maintain canonical, deterministic encoding; avoid platform-dependent behavior (endianness, locale, float NaNs ordering, etc.).
- Any change to public encoding/decoding requires:
  - Roundtrip tests (encode→decode→equal) for affected types.
  - Golden vector tests: verify bytes against saved fixtures for multiple versions if applicable.
  - Versioning notes and migration guidance when wire format changes.
- Keep the maintained bindings aligned: Rust Norito changes must be reflected in `python/norito_py`, `java/norito_java`, and `kotlin/core-jvm` when they touch shared codec behaviour or fixtures.
- Add unit tests for new or modified functions and error paths; prefer property tests where feasible.
- Test: `cargo test -p norito`.
- Follow root/crates `AGENTS.md` for formatting, linting, and dependency policy.

## Notes
- Coordinate changes with `iroha_data_model` and downstream consumers before altering encodings.
- Gate optional features behind flags and provide portable fallbacks.

## Tooling tip
- Python: if `python` is unavailable, use `python3` to run scripts.

## CRC64
- Algorithm: CRC64-XZ (ECMA polynomial `0x42F0E1EBA9EA3693`, reflected, init/xor all ones),
  implemented in `src/core/simd_crc64.rs`.
- Runtime selection: `crc64_fallback` is the portable slicing-by-16 reference; `hardware_crc64`
  and `Crc64Digest` use the PCLMULQDQ/PMULL kernel (`simd-accel`) only after it passes a startup
  parity check against the reference.
- Determinism: Parity tests ensure consistent outputs across platforms.

### Parity tests and benchmarks
- Run `cargo test -p norito` for the grouped tests including `tests/crc64.rs` and `tests/crc64_prop.rs`.
- Run `cargo bench -p norito --bench crc64` for `benches/crc64.rs`. It compares the portable reference, automatic dispatch and the target-specific variants. The default `node-codec` feature enables `simd-accel`, and the CPU paths check support at runtime.

## Performance Notes

- The checksum uses the in-house carry-less multiply kernel where available (see `## CRC64`).
- Buffer reservations and derive-provided length hints help minimize reallocations during serialization.

## Serialization
- Do not introduce direct `serde`/`serde_json` usage in this crate. Use Norito wrappers for JSON and binary encoding/decoding.
- JSON: `norito::json::{from_*, to_*, json!, Value}`; Binary: `norito::{Encode, Decode}`.
- If Serde interop is unavoidable for external types, isolate it behind Norito and avoid adding new serde dependencies.
