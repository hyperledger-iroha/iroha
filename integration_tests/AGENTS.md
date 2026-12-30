# AGENTS Instructions

These guidelines apply to the `integration_tests/` crate.

## Layout
- `src/` hosts reusable harness code (metrics parsing, sandbox helpers, SoraFS gateway coverage) plus the `sorafs_gateway_fixtures` binary (`cargo run -p integration_tests --features dev-tools --bin sorafs-gateway-fixtures`) that regenerates gateway fixtures.
- `tests/` is the primary suite of Rust integration tests (genesis, Sumeragi, permissions, Norito streaming, triggers, telemetry, SoraFS, etc.). Cargo exposes explicit harness crates, including:
  - `core_api`
  - `events_and_triggers`
  - `queries_and_proofs`
  - `network_functional`
  - `consensus_and_da`
  - `sumeragi`
  - `sumeragi_lanes`
  - `sumeragi_npos_committee_transition`
  - `nexus_and_streaming`
  The complete list is the `[[test]]` table in `integration_tests/Cargo.toml`.
- Scenario files remain under `tests/` and are pulled into those harnesses with `#[path = ...]`; keep a `//!` header on each scenario file.
- `fixtures/` contains pre-baked inputs (e.g., `ivm/*.to`, `sumeragi_*`, `norito_streaming/rans/*.json`). `iroha_test_samples/build.rs` stages canonical `.to` programs in its Cargo `OUT_DIR`; consumers use the sample crate's path helpers and never write generated fixtures into source.

## Features and environment
- Feature flags:
  - `telemetry` (default) enables metrics assertions.
  - `fault_injection` enables trigger-execution fault hooks; consensus faults are simulated only in `crates/iroha_sumeragi` (`specs/sumeragi.md` §13).
  - Norito FEC parity/recovery regression coverage runs unconditionally in `nexus_and_streaming` using local GF(256) helpers.
  - `js_host_parity` mirrors Kotodama host tests inside JS targets.
- Some tests require optional data:
  - The normal sample manifest excludes `default_executor`. Setting `IROHA_TEST_PREBUILD_DEFAULT_EXECUTOR=1` requires `fixtures/ivm/default_executor.to`, which is absent from this checkout.
  - Long-running or flaky suites stay `#[ignore]`; run with `cargo test -p integration_tests -- --ignored --nocapture`.
- The crate depends on `iroha_test_network` to start `iroha3d` child processes. It needs no external Docker Compose environment.

## Development workflow
- Keep new tests deterministic: avoid wall-clock sleeps, unbounded retries, or randomness without a seeded RNG.
- Prefer table-driven tests and explicit timeouts for networking and telemetry polling.
- When adding a new fixture, document it in `README.md`, keep it under `fixtures/`, and add a regeneration helper when possible (for example use `sorafs_gateway_fixtures` for gateway data).
- If a shared wire-format fixture or parity test currently checks Java SDK classes, extend the coverage so the Kotlin SDK is checked against the same fixture corpus too.
- Always run `cargo test -p integration_tests` before sending changes. To target a subset use `cargo test -p integration_tests --test <harness> <filter> -- --nocapture`.
- Prefer `cargo test -p integration_tests --test <harness> <filter> -- --nocapture` for targeted reruns; exact filters are module-qualified inside each grouped harness.
- `scripts/run_full_tests.sh` now reuses the workspace-built binaries for the network suite and provisions an isolated `IROHA_TEST_NETWORK_PERMIT_DIR` unless the caller already set one.
- Ordinary builds use Cargo and libtest concurrency defaults with incremental dev/test builds. For WSL or memory-constrained VMs, `scripts/run_full_tests.sh --wsl-safe` defaults to one Cargo job and one libtest thread, runs fast tests by package, disables incremental builds, serializes network tests, records resource snapshots and checks `MemAvailable` before each Cargo step.
- Keep high-count workspace integration suites grouped through explicit `[[test]]` harnesses in `Cargo.toml` instead of restoring Cargo's automatic one-file-one-binary test discovery.
- For local throughput, `scripts/run_full_tests.sh --fast` uses `scripts/cargo_fast.sh`; `--fast-zero-debug` and `--no-incremental` are available when you explicitly want that more aggressive mode.
- If a test requires an external binary or script, assert its presence (e.g., via `which`) and provide a helpful error.

## Documentation
- Each test crate must start with `//!` documentation describing the scenario, assumptions, and required features.
- Update `integration_tests/README.md` when introducing new suites, fixtures, or feature flags so CI and release engineers understand how to exercise them.

## Serialization
- Do not introduce direct `serde`/`serde_json` usage in this crate. Use Norito wrappers for JSON and binary encoding/decoding.
- JSON: `norito::json::{from_*, to_*, json!, Value}`; Binary: `norito::{Encode, Decode}`.
- If Serde interop is unavoidable for external types, isolate it behind Norito and avoid adding new serde dependencies.
