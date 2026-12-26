# IVM – Iroha Virtual Machine

**IVM** is a Rust library implementing the Iroha VM for executing Iroha smart contract bytecode. It implements the IVM instruction set (not RISC‑V) with a canonical 32‑bit wide instruction format, gas metering, and cryptographic helpers. Only aligned 32-bit IVM instructions are executable.

Kotodama smart contracts compile to IVM bytecode (`.to`); they do not target “risc5”/RISC‑V as a standalone ISA. Observable behavior and outputs are defined by IVM across all hardware. For the current architecture and its proof-admission boundary, see [docs/architecture_spec.md](docs/architecture_spec.md).

## Crate layout

- `src/ivm.rs` implements the interpreter. `src/memory.rs`, `src/registers.rs`, `src/gas.rs` and `src/host.rs` implement memory, register state, metering and the host interface.
- [ivm_abi](../ivm_abi/src/lib.rs) owns the instruction encoding, syscall numbers and program header. IVM re-exports these definitions.
- [kotodama_lang](../kotodama_lang/src/lib.rs) compiles Kotodama source to IVM bytecode.
- [Cargo.toml](Cargo.toml) lists the grouped integration tests and Criterion benchmarks. The [examples](examples) include an ADD/HALT program and a Kotodama tuple-return demo.

## Status

- Implemented:
  - One ABI V1 interpreter for every selected host policy.
  - 32 general-purpose registers with privacy tags and a 32-leaf Merkle commitment; five-bit register fields.
  - Region-based memory with permissions and alignment checks; bulk copy helpers.
  - A 58-opcode instruction set (scalar arithmetic, 64-bit memory, typed literals, control flow and host calls) with no vector, cryptographic or zero-knowledge opcodes; contracts reach hashing and signature verification through syscalls.
  - Gas metering with one fixed price per opcode.
  - Syscall/host trait with a default host implementation.
  - Host-side vector helpers with runtime SIMD detection (SSE/AVX/NEON) and scalar fallback; SHA-256 compression accelerated via Apple Metal when available.
  - Host-side AES, SHA-3, Poseidon helpers and BN254 utilities on CPU; Ed25519, ECDSA, and deterministic ML-DSA verification.
  - Declared state-access sets and transactional host checkpoints for host-side transaction scheduling.
  - OpenVerify IPA/Pasta proof-envelope verification in the host and bounded ZK trace logging (see `zk.rs` and `zk_verify.rs`).

### Gated test suites

- VRF tests (BLS/VRF helpers): gated by feature `ivm_vrf_tests`.
  - Run: `cargo test -p ivm --features ivm_vrf_tests vrf`
- ZK/backend-heavy tests (BN254, Poseidon parity, proof envelopes, and Merkle proofs): gated by feature `ivm_zk_tests`.
  - Run: `cargo test -p ivm --features ivm_zk_tests`
  - This keeps quick local runs fast while allowing full coverage on CI or dev machines.

### Zero-knowledge backend

`ivm` links the proof verifier from `iroha_zkp_halo2` unconditionally. Runtime application-proof checks go through typed OpenVerify IPA/Pasta envelopes. That verifier does not establish correctness of an IVM execution trace. The crate does not expose host recomputation helpers as Halo2 circuits; application circuits, proving keys, and public-instance bindings belong to the proof backend. There is no production verifier feature toggle.

Notes
- Real proving is not performed on consensus paths; the host verifies proofs only. Any future proving flows should run off‑chain or outside consensus‑critical logic.
- All paths remain deterministic across hardware (no nondeterministic parallel reductions). When acceleration is enabled, results are required to match scalar fallbacks bit‑for‑bit.
- CUDA bundle admission and the outstanding hardware qualification steps are documented in the [CUDA artifact record](cuda/README.md). Norito owns the separate [CRC64 and JSON acceleration paths](../norito/README.md#adaptive-acceleration-cpugpu-and-layout).

## Kotodama

High-level smart contract language targeting IVM bytecode:

- Grammar and syntax (implemented surface): `docs/kotodama_grammar.md`
- Gaps vs. implementation and roadmap: see `docs/kotodama_gap_analysis.md` and `../../roadmap.md`


## Features

Kotodama and IVM use one instruction set and one [48-byte ABI V1 header](../../specs/ivm_header.md).
The default compiler, loader and verifier use `iroha.ivm.c10.v1`. Each additional
[host policy](../../specs/runtime/ivm_host_profiles.md) requires a matching committed
selection and ABI hash. Nested contract calls stay within the caller's policy.

- **Register-based ISA:** 32 general-purpose **64-bit** registers (`r0`–`r31`) with `r0` fixed at zero. In zero-knowledge mode each register carries a 1-bit privacy tag. The ISA supports arithmetic (ADD, SUB, MUL, DIV, etc.), logic (AND, OR, XOR), memory loads/stores, control flow (jumps and branches), and system calls.
- **One Canonical Encoding:** Every executable instruction is one aligned 32-bit word. Program loading rejects compact and mixed-width streams before execution.
- **Memory Management:** Region-based memory with permission checks. Code, heap, input, output and stack regions are predefined. Misaligned or out-of-bounds accesses cause traps.
- **Indexed Literals:** `LDLIT` loads a validated pointer TLV and `LDI64` loads an exact signed scalar by a 16-bit table index, each in one word. Authenticated descriptor kinds, complete payload validation, and instruction-kind checks prevent aliases, malformed objects, and pointer/scalar confusion before execution.
- **Relaxed Direct Transfers:** The compiler uses one-word `JAL` for nearby calls/jumps and automatically relaxes farther targets to signed 24-bit `JMP`/`JALS` forms. `JALS` uses `r1` as the implicit link register.
- **Gas Accounting:** The caller supplies the gas budget. Nested invocations draw from the parent's remaining gas. Each opcode has a fixed price, and only `HALT` is free. Exhausting gas before completion traps. The header's `max_cycles` field bounds the ZK trace and must be zero outside ZK mode.
- **Extended Arithmetic:** Support for `DIVU`, `REMU`, `MULH` and `MULHU` instructions providing unsigned division, unsigned remainder and high-word multiplication.
- **Host Interoperability (Syscalls):** A trait-based host interface (`IVMHost`) allows the VM to invoke host environment services via the `SCALL` instruction (opcode `0x60`) carrying a 24-bit syscall number. `DefaultHost` provides bounded local/test services only; production ledger authority is supplied by Iroha Core's execution host.
- **Kotodama ABI V1 calls:** Every compiled function uses caller-owned argument and result tables, with addresses and counts in `r10`–`r13`. Each table is bounded to 8,192 words (64 KiB), and the runtime validates its ownership, initialization and lifetime. See the [calling convention](docs/calling_convention.md).
 - **SIMD Helpers:** CPU intrinsics (x86 SSE/AVX and AArch64 NEON) ship in every build and are selected at runtime after deterministic self-tests. The scalar implementation remains the fail-closed fallback. They accelerate host-side helpers only: the instruction set has no vector opcodes, vector registers or logical vector length. SHA-256 compression may use a Metal kernel on macOS when the `metal` feature is enabled.
 - **Apple Metal (feature: `metal`, macOS-only):** When enabled and a compatible device is present, Metal kernels accelerate the host-side vector helpers (`vadd*`, `vand`, `vxor`, `vor`) and SHA‑256 compression. The code is not compiled on non-macOS targets and falls back to CPU/SIMD when Metal is unavailable or disabled.
 - **CUDA (feature: `cuda`):** Linux/Windows daemon dependencies select the existing CUDA feature automatically. One source-owned optional authenticated bundle retains exact bytes through admission and launch. Current absent approval permits CPU-capable ordinary builds in every profile; supplied unreviewed, incomplete or malformed material fails integrity. No ordinary build or startup invokes a CUDA compiler.
- **ZK mode and execution proofs:** ZK mode tracks privacy tags, private memory and bounded diagnostic execution traces. Trace digests and Merkle logs do not prove execution correctness. Core rejects every `IvmProved` invocation and raw private-input access. Production private invocation requires the complete native STARK execution relation and authenticated finalized State foundation tracked in the [completion goals](../../specs/kotodama_ivm_completion.md).
- **Program hashing** uses `contract_code_hash` over the entire self-describing artifact including its header. `IVM::load_code` hashes the raw instruction image.
- **Bulk Memory Helpers:** `load_bytes` and `store_bytes` efficiently copy contiguous regions, speeding up cryptographic hashing and serialization.
- **Quantum-Resistant Signatures:** Deterministic ML‑DSA (Crystals Dilithium) verification ships in every IVM build. The shared `soranet_pq` verifier uses portable CLEAN verification when AArch64 NEON or SHA3 capability is unavailable; supported hardware retains acceleration with identical verification results.
- **SIMD Poseidon Hashing:** The host-side `poseidon2` and `poseidon6` helpers hash two or six 64-bit words over BN254 and automatically use deterministic hardware acceleration when supported by the host CPU. No opcode or syscall exposes them to contracts, and their 64-bit outputs are not commitments.
- **SIMD Field Arithmetic:** BN254 helpers are implemented on CPU with runtime SIMD detection plumbed through vector utilities. Wide reduction preserves four little-endian `u64` limbs on both 32-bit and 64-bit targets by decoding the reduced integer's fixed byte encoding. For benchmarking or deterministic testing, thread `AccelerationPolicy::with_forced_simd(Some(SimdChoice::{Scalar|Sse2|Avx2|Avx512|Neon}))` through `IvmConfig`, or call `ivm::set_forced_simd` in tests; unsupported requests automatically fall back to the scalar implementation to preserve safety. Future work: add architecture-specific intrinsics where beneficial.
- **Apple Metal Acceleration:** The process-owned queue and pipelines are shared through allocation-lifetime leases. Per-pipeline completed-dispatch receipts exclude startup probes and diagnostic kernels; the required `metal-hardware-tests` gate checks real execution and CPU parity. See [GPU qualification](docs/gpu_offloading.md#required-metal-execution-evidence). On macOS the host-side helpers for vector lanes (`vadd32`/`vadd64`/`vand`/`vxor`/`vor`), SHA‑256 compression and tree reductions, Keccak‑f1600, AES rounds/batches, and Ed25519 batch verification use Metal when a compatible device is present. Production selection comes from the node's `[accel]` configuration; local embeddings may use `AccelerationPolicy::with_metal(true)`. Developer-only environment shims are ignored by release builds. CPU/SIMD fallbacks retain identical semantics.
- **Optional backends remain deterministic:** Metal/CUDA are best-effort accelerators; when features are disabled or hardware is unavailable, helpers fall back to scalar/SIMD paths so results stay identical across hosts.
- **CUDA Acceleration:** The `cuda` feature covers the host-side helpers for vectors, SHA-256/Merkle, Keccak-f1600, Poseidon2/6, AES rounds/batches, BN254 arithmetic, Ed25519 batch verification and scheduler bitonic sort. The private source `REVIEWED_CUDA_BUNDLE_PINS` pins the raw signer key and canonical signed manifest; its current value is `None`. Absence refuses before CUDA discovery and staging, and ordinary callers retain complete CPU fallback. Runtime limits remain file-configured through `[accel].enable_cuda`, `[accel].max_gpus` and finite resource limits. Genuine signed PTX, independent review and native qualification remain open in [`cuda/README.md`](cuda/README.md).
- **Host-owned Transaction Scheduling:** Hosts schedule transactions and publish their declared writes; each IVM executes one contract invocation sequentially.
- **Startup Jingle:** When built with the optional `beep` feature,
  `irohad` calls `IVM::beep_music()` and plays a short tune when the
  configuration enables it. The tune is synthesized in-process as a WAV file
  and played with the platform's built-in player (`afplay` on macOS, `paplay`
  or `aplay` on Linux, PowerShell's `SoundPlayer` on Windows); hosts without a
  player or audio device skip it silently. Disable via `ivm.banner.beep = false`
  in your node config.
- **Merkle‑Backed Memory:** Memory writes only mark 32-byte leaves pending. The image's Merkle storage (leaf digests and canonical nodes, about three times the image) is allocated by the first root or path request, which hashes the pending leaves; ordinary execution never makes one. Later requests hash only the leaves written since, in parallel with Rayon for large updates. Authentication paths can be requested for proofs.
- **Governed Heap Growth:** Hosts set a per-runtime heap ceiling. `SYSCALL_GROW_HEAP` may extend the active heap only up to that ceiling and never beyond the ABI address window.
- **Declared Access Sets:** Hosts receive each transaction's declared state accesses and report observed accesses, so host schedulers derive conflicts from declarations rather than execution history.
- **Full-width cryptography:** Opcodes are limited to scalar operations with coherent register-sized semantics; none is cryptographic. Hashing (`crypto::sha256`, `crypto::sha3`, `crypto::keccak256`, …), signature verification (`crypto::verify_signature` for Ed25519, secp256k1 and ML-DSA), full-width commitments, curve points, and pairing statements use typed syscall or proof-envelope boundaries instead of truncated register values.

## Memory Model

The VM divides memory into a set of regions. Code is loaded starting at
`0x0000_0000` and is marked read/execute only.  The heap begins at
`0x0010_0000`; its ABI-v1 address window ends at `0x0020_0000`. Hosts may set a
smaller deterministic per-runtime ceiling, and `SYSCALL_GROW_HEAP` cannot grow
past it. Allocations are requested through `SYSCALL_ALLOC`.
The read-only input buffer begins at `0x0020_0000` (64&nbsp;KB) and the
read/write output buffer begins at `0x0021_0000` (32&nbsp;KB). Finally the stack
begins at `0x0030_0000`; ABI V1 deterministically derives its active
64&nbsp;KiB–4&nbsp;MiB limit from the invocation gas budget. All loads and stores are checked
for permissions and proper
alignment by [`Memory`](src/memory.rs).  Memory tracks pending writes in 32-byte leaves.
Root and path queries materialize the Merkle tree on demand. Later commits
can update affected paths or rebuild the tree for large batches.

## Opcode Reference

The high byte of each 32-bit instruction identifies its opcode. The remaining 24 bits encode operands.

- **0x01-0x2A:** Integer arithmetic and logical operations (`ADD`, `SUB`, `MULH`, `DIVU`, `ADDI`, `GCD`, `MEAN`, …).
- **0x30, 0x31, 0x34, 0x35:** Memory and indexed-literal access (`LOAD64`, `STORE64`, `LDLIT`, `LDI64`).
- **0x40-0x46, 0x48-0x4B:** Control flow (`BEQ`, `BNE`, `BLT`, `BGE`, `BLTU`, `BGEU`, `JAL`, `JALR`, `HALT`, `JMP`, `JALS`).
- **0x60:** Host call (`SCALL`, 24-bit syscall number).

Every other primary opcode is unassigned and rejected.

See [`docs/opcodes.md`](docs/opcodes.md) for the full opcode tables, operand conventions, and encoding details. The canonical helpers in `encoding::wide` and `instruction::wide` cover the entire surface and are used throughout Kotodama and the runtime.

## Syscall Interface

Contracts invoke ledger services through `SCALL` (opcode `0x60`). Its 24-bit
operand selects a syscall. The numeric assignments are listed in
[`ivm_abi/src/syscalls.rs`](../ivm_abi/src/syscalls.rs).  The host implementation determines the exact
semantics and gas costs of these calls. For reserved calls, the host quotes an
upper bound before dispatch. The VM reserves that amount and refunds the
difference from the actual cost. Staged calls debit each work phase before
performing it. See [syscall metering](docs/syscalls.md).

## Build and Usage

Ensure you have Rust (edition 2024 or later). To include IVM in your project, add to `Cargo.toml`:
```toml
ivm = { path = "path/to/ivm" }
```

Build the library and run the test-suite with Cargo:

```bash
cargo build -p ivm --release
cargo test -p ivm
```

To enable the optional startup jingle, build `iroha3d` with the `beep` feature:

```bash
cargo build -p irohad --bin iroha3d --features beep
```

With this feature the jingle is enabled by default. Set `ivm.banner.beep = false` in your configuration to disable
it for local runs.

Linux/Windows daemon dependencies automatically select IVM CUDA; local IVM builds
may select the existing `cuda` feature explicitly. Ordinary Cargo needs neither
`nvcc` nor a driver. The current absent source approval keeps CPU fallback in
every profile. With a genuine reviewed bundle, the sole canonical verifier
authenticates exact immutable source/PTX bytes before runtime discovery. Use
`[accel].enable_cuda` to control device use and `[accel].max_gpus` to cap the
device count (`0` means no cap). Shipping CUDA requires genuine source approval,
complete signed material and separate actual-device completion evidence; ordinary
CPU-capable builds provide none of that qualification.

You can also override CPU SIMD detection via configuration: set
`AccelerationPolicy::with_forced_simd(Some(SimdChoice::Scalar|Sse2|Avx2|Avx512|Neon))`
when building an `IvmConfig`, or call `ivm::set_forced_simd` in tests/benches.
The runtime validates that the requested backend is actually available; if not,
the scalar path is used to avoid undefined behaviour.

```bash
cargo build -p ivm --features cuda
```

See [docs/gpu_deployment.md](docs/gpu_deployment.md) for operational
policy, artifact requirements and hardware qualification checks.

Several small examples are provided. They can be executed with `cargo run`:

```bash
cargo run -p ivm --example add
cargo run -p ivm --example koto_tuple_return_demo
```

### Kotodama toolchain

`koto` (crate `kotodama_toolchain`) is the single V1 frontend for checking,
building, testing, formatting, documenting, explaining diagnostics, and
language-server integration:

```bash
# Parse, resolve, type-check, and analyze source
cargo run -p kotodama_toolchain --bin koto -- check path/to/contract.ko

# Emit machine-readable diagnostics
cargo run -p kotodama_toolchain --bin koto -- check --format json path/to/contract.ko

# Build a canonical deployable artifact and hash-keyed sidecars
cargo run -p kotodama_toolchain --bin koto -- build path/to/contract.ko

# Run contract tests
cargo run -p kotodama_toolchain --bin koto -- test path/to/contract.test.ko
```

## Benchmarking

Run the Criterion benchmarks in `benches/` with `cargo bench -p ivm`.
If the `gnuplot` command is missing you will see:

```
Gnuplot not found, using plotters backend
```

The benchmarks still execute, but installing `gnuplot` provides nicer graphs.
On Debian/Ubuntu:

```bash
sudo apt-get install gnuplot
```

On macOS (Homebrew):

```bash
brew install gnuplot
```
Run `cargo bench -p ivm --features bench --bench bench_field` to compare the BN254 backends.


The `bench_poseidon` benchmark measures performance of the Poseidon hashing
implementation and automatically selects the SIMD or scalar path.

Additional suggestions for optimising performance can be found in
[docs/performance_tasks.md](docs/performance_tasks.md).

## Merkle Commitments: VM vs Ledger

IVM computes register and memory commitments on demand. These roots describe
one execution state. They do not establish correct execution or ledger finality.

IVM re-exports `iroha_crypto::MerkleTree` and `MerkleProof`. Choose the proof
verifier for the tree's hash scheme. Both verifiers require a commitment
containing the authenticated root and exact leaf count.

- For VM byte trees, `MerkleTree::<[u8; 32]>::from_byte_chunks(bytes, 32)?`
  hashes zero-padded chunks with SHA-256. Internal nodes hash the concatenated
  child digests with SHA-256. An unpaired left child is promoted unchanged.
  Use `tree.get_proof(index)` and `proof.verify_sha256(&leaf, &commitment)`.
- Typed application trees use domain-separated leaf and internal hashes.
  Use `proof.verify(&leaf, &commitment)` for these proofs.

See the [shared Merkle implementation](../iroha_crypto/src/merkle.rs) for
the constructors and proof checks.

## Documentation

Generate HTML API docs using Cargo:

```bash
cargo doc -p ivm --open
```

This builds the crate documentation and opens it in your browser so you can
explore the VM implementation in detail.

You can skip building dependencies with `--no-deps`:

```bash
cargo doc -p ivm --no-deps
```

To include private items, run `cargo doc -p ivm --no-deps --document-private-items`.

The `instruction` module in the generated docs enumerates every opcode
constant used by the VM. A convenient summary is also provided in
[docs/opcodes.md](docs/opcodes.md).

## KOTODAMA Source Language

「言霊の幸わうブロックチェーン」

`kotodama` is a higher level language that compiles to IVM bytecode. The
compiler lives in `crates/kotodama_lang` and includes the lexer, parser,
semantic analysis, IR lowering, bytecode emitter, manifest generation, linting,
and source-analysis helpers. It produces the same `.to` bytecode understood by
the VM while surfacing first-release contract metadata for runtime admission and
scheduling.

## Example Programs

IVM programs consist of simple assembly instructions operating on 32
general‑purpose registers. Below are a few toy programs illustrating the style
of assembly understood by the VM. Pseudocode labels are used for clarity.

### Add two numbers

```asm
ADDI x1, x0, 2   ; load immediate 2
ADDI x2, x0, 3   ; load immediate 3
ADD  x3, x1, x2  ; x3 = x1 + x2
HALT             ; stop execution
```

### Conditional asset transfer

```asm
; x10..x14 hold TLV pointers to source, destination, asset definition,
; quantity and data space. Compare the scalar values in x15 and x16.
BLTU x15, x16, done     ; skip transfer when balance < amount
SCALL 0x2C              ; TRANSFER_ASSET_SCOPED
done:
HALT
```

## Specification Compliance

The interpreter and compiler target one final ABI V1. The [completion record](../../specs/kotodama_ivm_completion.md) distinguishes implemented components from open authenticated State, execution-proof, AXT, memory, hardware, publication and release gates. Component tests do not establish first-release readiness.


## Transaction Concurrency

IVM executes each contract's instruction stream sequentially; it has no in-VM block scheduler.
Transaction-level concurrency belongs to the host. The node pipeline derives deterministic access
sets, runs non-conflicting transactions concurrently, and commits results in canonical block order,
so every node computes the same state regardless of core count.

See `docs/parallel_execution.md` for the host-facing access-set and thread-limit contract.

## Validation Rules

Transactions may be rejected due to invalid signatures, missing authority, and incorrect currency denominations.
