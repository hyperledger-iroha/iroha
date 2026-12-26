<!--
  SPDX-License-Identifier: Apache-2.0
-->

# SM Feature Rollout & Telemetry Checklist

This checklist helps SRE and operator teams enable the SM (SM2/SM3/SM4) feature
set safely once the audit and compliance gates are cleared. Follow this document
alongside the configuration brief in `specs/crypto/sm_program.md` and the
legal/export guidance in `specs/crypto/sm_compliance_brief.md`.

## 1. Pre-flight Readiness
- [ ] Confirm the workspace release notes show `sm` as verify-only or signing,
      depending on the rollout stage.
- [ ] Verify the fleet is running binaries built from a commit that includes the
      SM telemetry counters and configuration knobs. (Target release TBD; track
      in the rollout ticket.)
- [ ] Run `scripts/sm_perf.sh --tolerance 0.25` on a staging node (per target
      architecture) and archive the summary output. The script now auto-selects
      the scalar baseline as a comparison target for acceleration modes
      (`--compare-tolerance` defaults to 5.25 while the SM3 NEON work lands);
      investigate or block the rollout if either the primary or comparison
      guard fails. When capturing on Linux/aarch64 Neoverse hardware, pass
      `--baseline crates/iroha_crypto/benches/sm_perf_baseline_aarch64_unknown_linux_gnu_<mode>.json --write-baseline`
      to overwrite the exported `m3-pro-native` medians with the host’s capture
      before shipping.
- [ ] Ensure `status.md` and the rollout ticket record the compliance filings for
      any nodes operating in jurisdictions that require them (see compliance brief).
- [ ] Confirm every node can verify each algorithm in the committed policy.
      Consensus validator keys have separate requirements.

## 2. Configuration and signing policy

1. Check the [SM configuration and signing policy](sm_config_migration.md).
   For a new network, include the complete algorithm list in signed genesis.
   For a running network, check the current committed policy.
2. For a test client, generate an SM2 key and client configuration in a
   private working directory. Both files contain private key material.
   Keep them out of logs, repositories and rollout evidence.

   ```bash
   umask 077
   cargo xtask sm-operator-snippet \
     --distid CN12345678901234 \
     --json-out sm2-key.json \
     --snippet-out client-sm2.toml
   ```

3. Check `GET /v1/node/capabilities` on each peer. Record
   `crypto.sm.enabled`, `crypto.sm.openssl_preview` and
   `crypto.sm.allowed_signing`. Only the last field describes ordinary
   signing permissions. The client snippet belongs on the client.

## 3. Telemetry & Monitoring
- Scrape Prometheus endpoints and ensure the following counters/gauges appear:
  - `iroha_sm_syscall_total{kind="verify"}`
  - `iroha_sm_syscall_total{kind="hash"}`
  - `iroha_sm_syscall_total{kind="seal|open",mode="gcm|ccm"}`
  - `iroha_sm_openssl_preview` (0/1 gauge reporting the preview toggle state)
  - `iroha_sm_syscall_failures_total{kind="verify|hash|seal|open",reason="..."}`
- Hook signing path once SM2 signing is enabled; add counters for
  `iroha_sm_sign_total` and `iroha_sm_sign_failures_total`.
- Create Grafana dashboards/alerts for:
  - Spikes in failure counters (window 5m).
  - Sudden drops in SM syscall throughput.
  - Differences between nodes (e.g., mismatched enablement).

## 4. Rollout Steps
| Phase | Actions | Notes |
|-------|---------|-------|
| Verification | Exercise SM2 verification on staging and monitor verification counters. | Check that ordinary admission rejects SM2 when the committed policy excludes it. |
| Signing pilot | Use selected test clients on a network whose policy includes SM2. | Verify every peer reports the same policy and can verify the signatures. |
| General availability | Expand client use after approval. | Require closed audit findings, updated compliance filings and a successful pilot. |

### Readiness Reviews
- **Verify-only readiness (SM-RR1).** Convene Release Eng, Crypto WG, Ops, and Legal. Require:
  - `status.md` notes compliance filing status + OpenSSL provenance.
  - `specs/crypto/sm_program.md` / `sm_compliance_brief.md` / this checklist updated within the last release window.
  - The staging network's signed policy and the capabilities response agree.
  - `scripts/sm_openssl_smoke.sh` + `scripts/sm_interop_matrix.sh` logs attached to the rollout ticket, both with exit code 0. For `sm_openssl_smoke.sh` this proves that the OpenSSL backend matched the Rust implementation for SM3, SM4-GCM and SM4-CCM on that machine; it exits 2 when any of them was skipped, for example because the provider lacks SM4-GCM or SM4-CCM. It does not compare SM2, which always uses the Rust implementation. For `sm_interop_matrix.sh` it proves that at least one tool was compared for SM2 and for SM3; the last line of its log names every comparison.
  - Telemetry dashboard (`iroha_sm_*`) reviewed for steady-state behaviour.
- **Signing pilot readiness (SM-RR2).** Additional gates:
  - Audit report for RustCrypto SM stack closed or RFC for compensating controls signed by Security.
  - Operator runbooks (facility-specific) updated with signing fallback/rollback steps.
  - Every peer reports `sm2` in `crypto.sm.allowed_signing`.
  - Document how to pause pilot clients while preserving verification of committed history.
- **GA readiness (SM-RR3).** Requires positive pilot report, updated compliance filings for all validator jurisdictions, signed telemetry baselines, and release ticket approval from Release Eng + Crypto WG + Ops/Legal triad.

## 5. Packaging & Compliance Checklist
- **Bundle OpenSSL/Tongsuo artifacts.** Ship OpenSSL/Tongsuo 3.0+ shared libraries (`libcrypto`/`libssl`) with every validator package or document the exact system dependency. Record the version, build flags, and SHA256 checksums in the release manifest so auditors can trace the supplier build.
- **Verify during CI.** Add a CI step that executes `scripts/sm_openssl_smoke.sh` against the packaged artifacts on each target platform. The job must fail if the preview flag is enabled but the provider cannot be initialised (missing headers, unsupported algorithm, etc.).
- **Publish compliance notes.** Update release notes / `status.md` with the bundled provider version, export-control references (GM/T, GB/T), and any jurisdiction-specific filings required for SM algorithms.
- **Operator runbook updates.** Document the upgrade flow: stage the new shared objects, restart peers with `crypto.enable_sm_openssl_preview = true`, confirm the `crypto.sm.openssl_preview` capability and `iroha_sm_openssl_preview` gauge flip to `true`, and keep a rollback plan (flip the config flag or revert the package) if preview telemetry deviates across the fleet.
- **Evidence retention.** Archive the build logs and signing attestations for the OpenSSL/Tongsuo packages alongside the validator release artefacts so future audits can reproduce the provenance chain.

## 6. Incident Response
- **Verification failure spikes.** Pause new pilot submissions, preserve the
  ability to verify committed signatures and capture comparative hashes and
  diagnostic logs. Follow the network's governance process for policy changes.
- **Performance regressions:** Compare SM metrics with Ed25519/SHA2 baselines.
  If ARM intrinsic path causes divergence, set `crypto.sm_intrinsics = "force-disable"`
  on a staging node and report findings.
- **Telemetry gaps:** If counters are missing or not updating, file an issue
  against Release Engineering; do not proceed with wider rollout until the gap
  is resolved.

## 7. Checklist Template
- [ ] Configuration staged and peer restarted.
- [ ] Telemetry counters visible and dashboards configured.
- [ ] Compliance/legal steps recorded.
- [ ] Rollout phase approved by Crypto WG / Release TL.
- [ ] Post-rollout review completed and findings documented.

Maintain this checklist in the rollout ticket and update `status.md` when the
fleet transitions between phases.
