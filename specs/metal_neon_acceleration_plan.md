# Metal & NEON Acceleration Plan (Swift & Rust)

This document captures the shared plan for enabling deterministic hardware
acceleration (Metal GPU + NEON/Accelerate SIMD + StrongBox integration) across
the Rust workspace and the Swift SDK. It addresses the roadmap items tracked
under **Hardware Acceleration Workstream (macOS/iOS)** and provides a hand-off
artifact for the Rust IVM team, Swift bridge owners, and telemetry tooling.

> Last updated: 2026-01-12  
> Owners: IVM Performance TL, Swift SDK Lead

## Goals

1. Reuse the Rust GPU kernels (Poseidon/BN254/CRC64) on Apple hardware via Metal
   compute shaders with deterministic parity against CPU paths.
2. Expose acceleration toggles (`AccelerationConfig`) end-to-end so Swift apps
   can opt into Metal/NEON/StrongBox while preserving ABI/parity guarantees.
3. Instrument CI + dashboards to surface parity/benchmark data and flag
   regressions across CPU vs GPU/SIMD paths.
4. Share StrongBox/secure-enclave lessons between Android (AND2) and Swift
   (IOS4) to keep signing flows deterministically aligned.

**Update (CRC64 + Stage‑1 refresh):** CRC64 GPU helpers are now wired into `norito::core::hardware_crc64` with a 192 KiB default cutoff (override via `NORITO_GPU_CRC64_MIN_BYTES` or explicit helper path `NORITO_CRC64_GPU_LIB`) while retaining SIMD and scalar fallbacks. JSON Stage‑1 cutovers were re-benchmarked (`examples/stage1_cutover` → `benchmarks/norito_stage1/cutover.csv`), keeping the scalar cutover at 4 KiB and aligning the Stage‑1 GPU default to 192 KiB (`NORITO_STAGE1_GPU_MIN_BYTES`) so small documents stay on CPU and large payloads amortize GPU launch costs.

## Deliverables & Owners

| Milestone | Deliverable | Owner(s) | Target |
|-----------|-------------|----------|--------|
| Rust WP2-A/B | Metal shader interfaces mirroring CUDA kernels | IVM Perf TL | Feb 2026 |
| Rust WP2-C | Metal BN254 parity tests & CI lane | IVM Perf TL | Q2 2026 |
| Swift IOS6 | Length-checked process settings (`connect_norito_acceleration_config_set_v1`) + SDK API + samples | Swift Bridge Owners | Current candidate qualification pending |
| Swift IOS5 | Sample apps/docs demonstrating config usage | Swift DX TL | Q2 2026 |
| Telemetry | Dashboard feeds w/ acceleration parity + benchmark metrics | Swift Program PM / Telemetry | Pilot data Q2 2026 |
| CI | XCFramework smoke harness exercising CPU vs Metal/NEON on device pool | Swift QA Lead | Q2 2026 |
| StrongBox | Hardware-backed signing parity tests (shared vectors) | Android Crypto TL / Swift Security | Q3 2026 |

## Interfaces & API Contracts

### Rust (`ivm::AccelerationConfig`)
- Keep existing fields (`enable_simd`, `enable_metal`, `enable_cuda`, `max_gpus`, thresholds).
- Add explicit Metal warm-up to avoid first-use latency (Rust #15875).
- Provide parity APIs returning status/diagnostics for dashboards:
  - e.g. `ivm::vector::metal_status()` -> {enabled, parity, last_error}.
- Output benchmarking metrics (Merkle tree timings, CRC throughput) via
  telemetry hooks for `ci/xcode-swift-parity`.
- IVM checks its embedded `ivm_kernels.metallib` against the pinned digest.
  [FASTPQ Metal](../crates/fastpq_prover/src/metal_artifact.rs) separately
  admits the embedded `fastpq.metallib` on `aarch64-apple-darwin` before
  device selection. Both use offline compilation. Runtime source compilation
  and library path overrides are unavailable. If admission or pipeline loading
  fails, optional execution retains the deterministic CPU path and a required
  hardware check fails.

### C FFI (`connect_norito_bridge`)
- The single current `connect_norito_acceleration_config` includes the complete 80-byte process resource-limit record at offset 104; the complete C record is 184 bytes on supported 64-bit targets. The setter returns status (`0` applied requested policy, `-2` malformed without mutation, `-3` wrong record length). All three V1 exports require exact caller lengths and are mandatory native-loader admission symbols. Retired size-less exports and prior layout decoders are removed.
- Getter coverage now includes `connect_norito_acceleration_config_get_v1` (config only) and `connect_norito_acceleration_state_get_v1` (config + parity) to mirror the setter.
- Document struct layout in header comments for SwiftPM/XCFramework consumers.

### Swift (`AccelerationSettings`)
- Defaults: SIMD, Metal and CUDA enabled, optional counts omitted (inherit), and the same finite process resource envelope as Rust. Actual use still requires supported qualified hardware.
- Counts are unsigned and explicit zero is preserved; malformed negative/overflowing values fail decoding. `apply()` reports whether the native bridge accepted the requested policy; runtime status establishes actual availability.
- `AccelerationSettings.runtimeState()` now surfaces the `connect_norito_acceleration_state_get_v1`
  payload (config + Metal/CUDA parity status) so Swift dashboards emit the same telemetry
  as Rust (`supported/configured/available/parity`). The helper returns `nil` when the
  bridge is absent to keep tests portable.
- `AccelerationBackendStatus.lastError` copies the disable/error reason from
  `connect_norito_acceleration_state_get_v1` and frees the native buffer once the string is
  materialised so mobile parity dashboards can annotate why Metal/CUDA were disabled on
  each host.
- `AccelerationSettingsLoader` (`IrohaSwift/Sources/IrohaSwift/AccelerationSettingsLoader.swift`,
  tests under `IrohaSwift/Tests/IrohaSwiftTests/AccelerationSettingsLoaderTests.swift`) now
  reads an explicitly provided configuration URL or the bundled canonical document,
  then ordinary defaults. Production policy uses `[accel]` and
  `[accel.resource_limits]`; environment-first loading and recursive section aliases
  are removed. `fromJSON` separately decodes a direct settings document.
- Update sample apps & README to show toggles and telemetry integration.

### Telemetry (Dashboards + Exporters)
- Parity feed (mobile_parity.json):
  - `acceleration.metal/neon/strongbox` -> {enabled, parity, perf_delta_pct}.
  - Accept `perf_delta_pct` baseline CPU vs GPU comparison.
  - `acceleration.metal.disable_reason` mirrors `AccelerationBackendStatus.lastError`
    so Swift automation can flag disabled GPUs with the same fidelity as the Rust
    dashboards.
- CI feed (mobile_ci.json):
  - `acceleration_bench.metal_vs_cpu_merkle_ms` -> {cpu, metal}
  - `acceleration_bench.neon_crc64_throughput_mb_s` -> Double.
- Exporters must source metrics from Rust benchmarks or CI runs (e.g., run
  Metal/CPU microbench as part of `ci/xcode-swift-parity`).

### Configuration knobs & defaults (WP6-C)
- `AccelerationConfig` defaults: `enable_metal = true` on macOS builds, `enable_cuda = true` when the CUDA feature is compiled, `max_gpus = None` (no cap). The Swift `AccelerationSettings` wrapper inherits the same defaults through `connect_norito_acceleration_config_set_v1`.
- Norito Merkle heuristics (GPU vs CPU): `merkle_min_leaves_gpu = 8192` enables GPU hashing for trees with ≥8192 leaves; backend overrides (`merkle_min_leaves_metal`, `merkle_min_leaves_cuda`) default to the same threshold unless explicitly set.
- CPU preference heuristics (SHA2 ISA present): on both AArch64 (ARMv8 SHA2) and x86/x86_64 (SHA-NI) the CPU path remains preferred up to `prefer_cpu_sha2_max_leaves_* = 32_768` leaves; above that the GPU threshold applies. These values are configurable via `AccelerationConfig` and should be adjusted only with benchmark evidence.

## Testing Strategy

1. **Unit parity tests (Rust)**: ensure Metal kernels match CPU outputs for
   deterministic vectors; run under `cargo test -p ivm --features metal`.
   `crates/fastpq_prover/src/metal.rs` now ships macOS-only parity tests that
   exercise FFT/IFFT/LDE and Poseidon against the scalar reference.
2. **Swift smoke harness**: extend IOS6 test runner to execute CPU vs Metal
   encoding (Merkle/CRC64) on both emulators and StrongBox devices; compare
   results and log parity status.
3. **CI**: update `norito_bridge_ios.yml` (already calls `make swift-ci`) to push
   acceleration metrics to artifacts; ensure the run confirms Buildkite
   `ci/xcframework-smoke:<lane>:device_tag` metadata before publishing harness changes,
   and fail the lane on parity/benchmark drift.
4. **Dashboards**: new fields now render in CLI output. Ensure exporters produce
   data before flipping dashboards live.

## WP2-A Metal Shader Plan (Poseidon Batches)

The first WP2 milestone covers the planning work for the Poseidon Metal kernels
that mirror the CUDA implementation. The plan splits the effort into kernels,
host scheduling, and shared constant staging so later work can focus purely on
implementation and testing.

### Kernel Scope

1. `poseidon_permute`: permutes `state_count` independent states. Shipping
   Goldilocks dispatches assign one state to each lane and run all
   `TOTAL_ROUNDS` iterations using threadgroup-shared round constants.
2. `poseidon_hash_columns`: reads the sparse `PoseidonColumnSlice` catalogue and
   performs Merkle-friendly hashing of every column (matching the CPU’s
   `PoseidonColumnBatch` layout). It uses the same threadgroup constants as the
   permute kernel; the Metal host divides large inputs into adaptive column
   ranges and pipelines those dispatches through completion-backed slots.
### Command Scheduling & Host Contracts

- Every kernel dispatch runs through `MetalPipelines::command_queue`, which
  enforces the adaptive scheduler (target ~2 ms) and the queue fan-out controls
  exposed via `FASTPQ_METAL_QUEUE_FANOUT` and
  `FASTPQ_METAL_COLUMN_THRESHOLD`. The warm-up path in `with_metal_state`
  compiles all three Poseidon kernels up-front so the first dispatch does not
  pay a pipeline creation penalty.
- Threadgroup width is selected from the device limits and may be pinned with
  `FASTPQ_METAL_POSEIDON_LANES` for profiling in debug builds (release builds
  ignore it). Goldilocks grids are sized from
  the actual state count with one state per lane; BN254 retains a separate,
  internal device-derived multi-state geometry.
- Column staging follows the same double-buffered pool already used by the FFT
  pipelines. The Poseidon kernels accept raw pointers into that staging buffer
  and never touch global heap allocations, which keeps memory-determinism
  aligned with the CUDA host.

### Shared Constants

- The `PoseidonSnapshot` manifest described in
  `specs/fastpq/poseidon_metal_shared_constants.md` is now the canonical
  source for the round constants and MDS matrix. Both Metal (`poseidon.metal`)
  and CUDA (`fastpq_cuda.cu`) kernels must be regenerated whenever the manifest
  changes.
- WP2-B will add a tiny host loader that reads the manifest at runtime and
  emits the SHA-256 into telemetry (`acceleration.poseidon_constants_sha`) so
  parity dashboards can assert that the shader constants match the published
  snapshot.
- During warm-up we will copy the `TOTAL_ROUNDS x STATE_WIDTH` constants into a
  `MTLBuffer` and upload it once per device. Each kernel then copies the data
  into threadgroup memory before processing its chunk, ensuring deterministic
  ordering even when multiple command buffers run in flight.

### Validation Hooks

- Unit tests (`cargo test -p fastpq_prover --features fastpq-gpu`) will grow an
  assertion that hashes the embedded shader constants and compares them with
  the manifest’s SHA before executing the GPU fixture suite.
- The existing kernel statistics controls (`FASTPQ_METAL_TRACE`,
  `FASTPQ_METAL_QUEUE_FANOUT`, queue depth telemetry) become required evidence
  for WP2 exit: every test run must prove that the scheduler never violates the
  configured fan-out and that the batched trace kernels keep the queue below the
  adaptive window.
- The Swift XCFramework smoke harness and the Rust benchmark runners will start
  exporting `acceleration.poseidon.permute_p90_ms{cpu,metal}` so WP2-D can chart
  Metal-vs-CPU deltas without reinventing new telemetry feeds.

## WP2-B Poseidon Manifest Loader & Self-Test Parity

- `fastpq_prover::poseidon_manifest()` now embeds and parses
  `artifacts/poseidon/constants.ron`, computes its SHA-256
  (`poseidon_manifest_sha256()`), and validates the snapshot against the CPU
  poseidon tables before any GPU work runs. `build_metal_context()` logs the
  digest during warm-up so telemetry exporters can publish
  `acceleration.poseidon_constants_sha`.
- The manifest parser rejects mismatched width/rate/round-count tuples and
  ensures the manifest MDS matrix equals the scalar implementation, preventing
  silent drift when the canonical tables are regenerated.
- Added `crates/fastpq_prover/tests/poseidon_manifest_consistency.rs`, which
  parses the Poseidon tables embedded in `poseidon.metal` and
  `fastpq_cuda.cu` and asserts that both kernels serialize exactly the same
  constants as the manifest. CI now fails if someone edits the shader/CUDA
  files without regenerating the canonical manifest.
- Future parity hooks (WP2-C/D) can reuse `poseidon_manifest()` to stage the
  round constants into GPU buffers and to expose the digest via Norito
  telemetry feeds.

## WP2-C BN254 Metal Pipelines & Parity Tests

- **Scope & gap:** Host FFT/LDE dispatchers, parity harnesses, and the `bn254_status()` smoke check are compiled for the parity tests only (no production path dispatches BN254 FFT/LDE on Metal yet), and `crates/fastpq_prover/metal/kernels/bn254.metal` now implements the Montgomery primitives plus threadgroup-synchronized FFT/LDE loops. Each dispatch runs an entire column inside a single threadgroup with per-stage barriers, so the kernels exercise the staged manifests in parallel. Telemetry is now wired and scheduler overrides are honored so we can gate the default-on rollout with the same evidence we use for the Goldilocks kernels.
- **Kernel requirements:** ✅ reuse the staged twiddle/coset manifests, convert inputs/outputs once, and execute all radix-2 stages inside the per-column threadgroup so we don’t need multi-dispatch synchronisation. Montgomery helpers remain shared between FFT/LDE so only the loop geometry changed.
- **Host wiring:** ✅ `crates/fastpq_prover/src/metal.rs` stages canonical limbs, zero-fills the LDE buffer, selects a single threadgroup per column, and keeps these dispatchers and `bn254_status()` test-only until a production consumer exists; the BN254 Poseidon word-batch path loads its own narrow pipeline context. No extra host changes are required for telemetry.
- **Build guards:** the `fastpq.metallib` ships the tiled kernels, so CI still fails fast if the shader drifts. Any future optimisations stay behind telemetry/feature gates rather than compile-time switches.
- **Parity fixtures:** ✅ `bn254_parity` tests continue to compare GPU FFT/LDE outputs against CPU fixtures and now run live on Metal hardware; keep tampered-manifest tests in mind if new kernel code paths appear.
- **Telemetry & benchmarks:** `fastpq_metal_bench` now emits:
  - a `bn254_dispatch` block only when captured kernel samples actually contain FFT/LDE single-column BN254 dispatches; and
  - a `bn254_metrics` block for the genuinely BN254 `bn254_poseidon_words` operation, exported as `acceleration.bn254_poseidon_ms` for the CPU baseline plus Metal.
  Generic FFT/IFFT/LDE and column-Poseidon timings use Goldilocks inputs and are no longer mislabeled as BN254 metrics. Dedicated Metal BN254 FFT/LDE benchmark operations remain outstanding; low-level hardware parity already covers those kernels. The benchmark wrapper copies present maps into wrapped artefacts, and `FASTPQ_METAL_THREADGROUP` applies to BN254 FFT/LDE dispatches for reproducible low-level sweeps.【crates/fastpq_prover/src/bin/fastpq_metal_bench.rs:1764】【crates/fastpq_prover/src/bin/fastpq_metal_bench.rs:2219】【scripts/fastpq/wrap_benchmark.py:1268】

## Open Questions (Resolved May 2027)

1. **Metal resource lifetime:** the process-owned device registry retains exact
   physical-device qualification and health. Applying policy and constructing an
   idle VM defer discovery; explicit availability queries and actual dispatch
   still require qualification. Selection owns calibration on first use.
   `crates/ivm/src/vector.rs::with_metal_state_reuses_cached_state` checks reuse,
   while the required hardware suite verifies every production pipeline.
2. **Benchmark baselines:** Metal lanes must remain within 20 % of the CPU
   baseline for FFT/IFFT/LDE and within 15 % for Poseidon CRC/Merkle helpers;
   alerting should fire when `acceleration.*_perf_delta_pct > 0.20` (or missing)
   in the mobile parity feed. IFFT regressions observed in the 20 k trace bundle
   are now gated by the queue override fix noted in WP2-D.
3. **StrongBox fallback:** Swift follows the Android fallback playbook by
   recording attestation failures in the support runbook
   (`specs/sdk/swift/support_playbook.md`) and automatically switching to
   the documented HKDF-backed software path with audit logging; parity vectors
   stay shared via the existing OA fixtures.
4. **Telemetry storage:** Acceleration captures and device pool proofs are
   archived under `configs/swift/` (e.g.,
   `configs/swift/xcframework_device_pool_snapshot.json`), and exporters
   should mirror the same layout (`artifacts/swift/telemetry/acceleration/*.json`
   or `.prom`) so Buildkite annotations and portal dashboards can ingest the
   feeds without ad-hoc scraping.

## Next Steps (Feb 2026)

- [x] Rust: land Metal host integration (`crates/fastpq_prover/src/metal.rs`) and
      expose the kernel interface for Swift; doc hand-off tracked alongside the
      Swift bridge notes.
- [x] Swift: expose SDK-level acceleration settings (done Jan 2026).
- [x] Telemetry: `scripts/acceleration/export_prometheus.py` now converts
      `cargo xtask acceleration-state --format json` output into a Prometheus
      textfile (with optional `--instance` label) so CI runs can attach GPU/CPU
      enablement, thresholds, and parity/disable reasons directly to textfile
      collectors without bespoke scraping.
- [x] Swift QA: `scripts/acceleration/acceleration_matrix.py` aggregates multiple
      acceleration-state captures into JSON or Markdown tables keyed by device
      label, giving the smoke harness a deterministic “CPU vs Metal/CUDA” matrix
      to upload alongside the sample-app smokes. The Markdown output mirrors the
      Buildkite evidence format so dashboards can ingest the same artefact.
- [x] Update status.md now that `irohad` ships the queue/zero-fill exporters and
      the env/config validation tests cover the Metal queue overrides, so WP2-D
      telemetry + bindings have live evidence attached.【crates/irohad/src/main.rs:2664】【crates/iroha_config/tests/fastpq_queue_overrides.rs:1】【status.md:1546】

Telemetry/export helper commands:

```bash
# Prometheus textfile from a single capture
cargo xtask acceleration-state --format json > artifacts/acceleration_state_macos_m4.json
python3 scripts/acceleration/export_prometheus.py \
  --input artifacts/acceleration_state_macos_m4.json \
  --output artifacts/acceleration_state_macos_m4.prom \
  --instance macos-m4

# Aggregate multiple captures into a Markdown matrix
python3 scripts/acceleration/acceleration_matrix.py \
  --state macos-m4=artifacts/acceleration_state_macos_m4.json \
  --state sim-m3=artifacts/acceleration_state_sim_m3.json \
  --format markdown \
  --output artifacts/acceleration_matrix.md
```

## WP2-D Release Benchmark & Binding Notes

- **20 k-row release capture:** Recorded a fresh Metal vs CPU benchmark on macOS 14
  (arm64, lane-balanced parameters, padded 32,768-row trace, two column batches) and
  checked the JSON bundle into `fastpq_metal_bench_20k_release_macos14_arm64.json`.
  The benchmark exports per-operation timings plus Poseidon microbench evidence so
  WP2-D has a GA-quality artefact tied to the new Metal queue heuristics. Headline
  deltas (full table lives in `specs/benchmarks.md`):

  | Operation | CPU mean (ms) | Metal mean (ms) | Speedup |
  |-----------|---------------|-----------------|---------|
  | FFT (32,768 inputs) | 12.741 | 10.963 | 1.16× |
  | IFFT (32,768 inputs) | 17.499 | 25.688 | 0.68× *(regression: queue fan-out throttled to keep determinism; needs follow-up tuning)* |
  | LDE (262,144 inputs) | 68.389 | 65.701 | 1.04× |
  | Poseidon hash columns (524,288 inputs) | 1,728.835 | 1,447.076 | 1.19× |

  These historical captures record `zero_fill` timings (9.651 ms for 33,554,432 bytes)
  and scalar `poseidon_microbench` timings (596.229 ms vs 656.251 ms, 1.10×).
  Preserve those values as historical measurements. They do not measure the
  six-lane construction; fresh [V1 benchmark evidence](fastpq_benchmark_v1.md) is required.
- **Bindings/docs cross-link:** `specs/benchmarks.md` now references the
  release JSON and reproducer command, the Metal queue overrides are validated
  via `iroha_config` env/manifest tests, and `irohad` publishes live
  `fastpq_metal_queue_*` gauges so dashboards flag IFFT regressions without
  ad-hoc log scraping. Swift’s `AccelerationSettings.runtimeState` exposes the
  same telemetry payload shipped in the JSON bundle, closing the WP2-D
  binding/doc gap with a reproducible acceptance baseline.【crates/iroha_config/tests/fastpq_queue_overrides.rs:1】【crates/irohad/src/main.rs:2664】
- **IFFT queue fix:** Inverse FFT batches now skip multi-queue dispatch whenever
  the workload barely meets the fan-out threshold (16 columns on the lane-balanced
  profile), removing the Metal-vs-CPU regression called out above while keeping
  large-column workloads on the multi-queue path for FFT/LDE/Poseidon.
