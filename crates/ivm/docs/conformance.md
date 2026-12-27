# IVM Conformance & Test Vectors

This checklist pins required golden tests/vectors and their locations to keep implementations stable across changes.

- Decoder/Encoder
  - Canonical IVM 32-bit words roundtrip; compact and mixed-width streams are rejected.
  - Deployable-artifact admission rejects unassigned opcode bytes (`InvalidOpcode`, any byte outside the 58 ABI V1 opcodes) and noncanonical opcode forms before control-flow analysis. `max_decoded_ops` is a local cache-retention limit: streams at or below the limit are cacheable, while larger valid streams decode without being cached and remain subject to the consensus instruction limit at admission.
  - Files: `crates/ivm/tests/decoder_roundtrip.rs`, `crates/ivm/tests/contract_artifact.rs`, `crates/ivm/tests/predecode_max_ops.rs`

- Opcode Semantics
  - Arithmetic/bit/branch/memory ops including overflow and alignment traps.
  - Files: `crates/ivm/tests/op_semantics.rs`

- Pointer‑ABI TLVs
  - Check big-endian type and payload length, version 1, type policy and Iroha Hash of the payload. `IVM::validate_tlv` accepts public envelopes in INPUT, allocated HEAP and exact indexed literals. `Memory::validate_tlv` is INPUT-only.
  - Files: `crates/ivm/tests/tlv_examples.rs`, `crates/ivm/tests/pointer_tlv.rs`
  - Docs: `crates/ivm/docs/tlv_examples.md`

- Syscall ABI
  - Number ranges, argument placement, pointer returns in `r10`, and permission enforcement via `CoreHost`.
  - Docs: `crates/ivm/docs/syscalls.md`

- Gas Schedule
  - Check fixed opcode charges, host work and the independent gas schedule hash against the golden values.
  - Files: `crates/ivm/tests/gas_golden.rs`, `crates/ivm/tests/gas_schedule_hash.rs`

- Predecoder Vectors
  - Canonical wide streams decode identically across allowed header/metadata variants.
  - Generator: `cargo run --locked -p ivm --features dev-tools --bin ivm_fixture_export -- --write`
  - Check: `cargo run --locked -p ivm --features dev-tools --bin ivm_fixture_export -- --check`
  - Output: `crates/ivm/tests/fixtures/predecoder/mixed/` (`code.bin`, `decoded.json`, `index.json`, `artifacts/*.to`); every decoded instruction is four bytes.

- Cross‑Backend Vectors
  - Host-side vector and cryptographic helpers produce identical outputs across scalar/SIMD/GPU.
  - Files: `crates/ivm/tests/crypto_vectors.rs`

- ZK Mode
  - Trace commitment and padding semantics, with and without the diagnostic trace.
  - Files: `crates/ivm/tests/zk_trace.rs`

Maintainers: update this file when adding new opcodes, syscalls, or encoding changes. Tie each change to explicit tests.
