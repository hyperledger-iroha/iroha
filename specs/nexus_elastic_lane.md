---
title: Elastic Lane Provisioning (NX-7)
sidebar_label: Elastic Lane Provisioning
description: Bootstrap workflow for creating Nexus lane manifests, catalog entries, and rollout evidence.
---

# Elastic Lane Provisioning Toolkit (NX-7)

A data space owns its validator committee and policy. Each lane references
one data space. For a running network, use the governed deployment workflow
in [Network deployment](network_deployment.md). The offline helper prepares
files for review. It does not authorize, sign or apply a catalog change.

## 1. Inputs

Use the approved data space manifest hash and a roster of public validator
bindings. Supply one JSON object per line in `--validators-file`, or pass
each JSON object with `--validator`. Each object requires the canonical
account in `validator` and its consensus peer identity in `peer_id`.
The optional `torii_url` identifies the peer's public HTTP endpoint.
For a committee of `3f + 1` validators, the planner derives
`fault_tolerance = f` and `quorum = 2f + 1`, with `1 <= f <= 10`.
Check the authorities, peer identities, routing and governance module against
the selected network before using the files.

## 2. Generate the offline plan

Set `DATA_SPACE_HASH` to the approved 32-byte hash in hex and
`VALIDATOR_BINDINGS` to the roster file. This example uses the third lane
in a three-lane catalog. Add `--dry-run` to preview the summary and TOML
without writing files.

```bash
scripts/nexus_lane_bootstrap.sh \
  --lane-alias payments \
  --lane-id 2 \
  --dataspace-alias payments \
  --dataspace-hash "${DATA_SPACE_HASH:?required}" \
  --governance-module parliament \
  --settlement-handle xor_global \
  --validators-file "${VALIDATOR_BINDINGS:?required}" \
  --protected-namespace payments \
  --description "Interbank payments" \
  --telemetry-contact payments-ops@sora.org \
  --output-dir artifacts/nexus/payments_lane
```

The wrapper imports the pure planner from the checkout's Python SDK.
It reads the first eight hash bytes as a little-endian unsigned data space ID. An explicit
`--dataspace-id` checks that derivation. The reserved `universal` data
space has ID zero. The lane index and data space ID are independent.

To encode a separate Space Directory grant for the same data space, add
`--encode-space-directory "$CAPABILITY_JSON"`. Supply an approved
`AssetPermissionManifest` with a matching `dataspace` field. The wrapper
runs `cargo xtask space-directory encode` and stages the payload alongside
the plan. Use `--space-directory-out payments.capability.to` to choose a
file name under `--output-dir`. A dry run only previews the command.

## 3. Review the files

- `<alias>.manifest.json` is a native lane governance manifest. Preserve
  the exact alias, including case, in the registry filename. Space Directory
  asset-permission manifests use a separate schema and encoder.
- `<slug>.catalog.toml` contains proposed lane, data space and routing
  entries. Merge the lane into the appropriate catalog. For an existing
  data space, reuse its descriptor and check its roster and quorum.
  Do not append a second descriptor. Verify `nexus.lane_count` covers
  the new index and that the governance module is configured.
- `<slug>.summary.json` records the inputs for review. The segment
  labels are for diagnostics. Core derives the physical store identities.
- When requested, `<slug>.manifest.to` holds the separate capability.
  Check `space_directory_encode.command` and `space_directory_encode.executed`
  in the summary. Encoding must succeed before any files are published.

Use `--force` only for deliberate replacements. For a prepared node,
validate its full configuration with `iroha3d --config path/to/config.toml
--check-config` under its selected profile. Check registry and lifecycle
readiness separately after authorized deployment.

## 4. Build a registry distribution bundle

Once the manifest, catalog snippet, and summary are ready, package them for distribution to your
validators. The new bundler script copies manifests into the layout expected by
`nexus.registry.manifest_directory` / `cache_directory`, emits a governance catalog overlay so
modules can be swapped without editing the main config, and optionally archives the bundle:

```bash
scripts/nexus_lane_registry_bundle.sh \
  --manifest artifacts/nexus/payments_lane/payments.manifest.json \
  --output-dir artifacts/nexus/payments_lane/registry_bundle \
  --default-module parliament \
  --module name=parliament,module_type=parliament,param.quorum=3 \
  --bundle-out artifacts/nexus/payments_lane/registry_bundle.tar.gz
```

Results:

1. `manifests/<alias>.manifest.json` — copy these into `nexus.registry.manifest_directory`.
2. `cache/governance_catalog.json` — drop into `nexus.registry.cache_directory` to override or swap
   governance modules (`--module …` entries override the cached catalog). This is the pluggable
   module path for NX-2: replace a module definition, re-run the bundler, and distribute the cache
   overlay without touching `config.toml`.
3. `summary.json` — includes SHA-256 / Blake2b digests for every manifest plus the overlay metadata.
4. Optional `registry_bundle.tar.*` archive — ready for Secure Copy / artifact storage.

If your deployment mirrors bundles to air‑gapped hosts, sync the entire output directory (or the
generated tarball). Online nodes can mount the manifest directory directly while offline nodes
consume the tarball, extract it, and copy the manifests + cache overlay into their configured paths.

## 5. Validator smoke tests

After Torii restarts, run the new smoke helper to verify the lane reports `manifest_ready=true`,
metrics expose the expected lane count, and the sealed gauge is clear. Lanes that require a manifest
must now expose a non-empty `manifest_path`—the helper fails fast when that evidence is missing so
NX-7 change controls include the signed bundle references automatically:

```bash
python3 scripts/nexus_lane_smoke.py \
  --lifecycle-file artifacts/nexus/lanes/nexus_lifecycle.json \
  --metrics-url https://torii.example.com/metrics \
  --lane-alias payments \
  --expected-lane-count 3 \
  --min-da-quorum 0.95 \
  --max-oracle-staleness 75 \
  --expected-oracle-twap 60 \
  --oracle-twap-tolerance 5 \
  --max-oracle-haircut-bps 75 \
  --min-settlement-buffer 0.25 \
  --min-block-height 1000 \
  --max-finality-lag 4 \
  --max-settlement-backlog 0.5 \
  --max-headroom-events 0 \
  --min-teu-capacity 64 \
  --max-teu-slot-commit-ratio 0.85 \
  --max-teu-deferrals 0 \
  --max-must-serve-truncations 0 \
  --max-slot-p95 1000 \
  --max-slot-p99 1100 \
  --min-slot-samples 10
```

The script exits non-zero if the lane is
missing, sealed, or metrics/telemetry drift from the expected values. Use the new `--min-block-height`,
`--max-finality-lag`, `--max-settlement-backlog`, and `--max-headroom-events` knobs to keep per-lane
block height/finality/backlog/headroom telemetry within your operational envelopes. Pair them with
`--max-slot-p95/--max-slot-p99` (plus `--min-slot-samples`) to enforce the NX-18 slot-duration SLO
directly inside the smoke helper, and pass
`--allow-missing-lane-metrics` only when staging clusters have not yet exposed those gauges
(production evidence should keep the defaults enforced).

`--lifecycle-file` is the only lane-catalog input: a recorded `LaneLifecycleStatusV1`
document (the `GET /v1/nexus/lifecycle` shape). It must not be a `/v1/sumeragi/status`
or `/v1/sumeragi/lanes` capture.

The same helper now enforces scheduler load-test telemetry. Use `--min-teu-capacity` to prove each
lane reports a non-zero `nexus_scheduler_lane_teu_capacity`, gate the slot utilisation with
`--max-teu-slot-commit-ratio` (compares `nexus_scheduler_lane_teu_slot_committed` against capacity),
and keep the deferral/truncation counters at zero via `--max-teu-deferrals` and
`--max-must-serve-truncations`. These knobs turn the NX-7 "deeper validator load tests" requirement
into a repeatable CLI check: the smoke helper fails when a lane defers PQ/TEU work or when the
committed TEU per slot creeps beyond the configured headroom, and the CLI prints the per-lane
capacity/ratio/deferral summary so evidence packets capture the same numbers that CI validated.

After the smoke run succeeds, archive the Prometheus snapshot and slot summary with
`python3 scripts/telemetry/bundle_slot_artifacts.py --metrics <metrics.prom> --summary artifacts/nx18/slot_summary.json --out-dir artifacts/nx18`.
The helper copies both artefacts into `artifacts/nx18/` and emits `slot_bundle_manifest.json`
with SHA-256 digests so the NX-18 evidence bundle contains exactly what the gate evaluated.

For air-gapped validations (or CI) you can replay a captured Nexus lifecycle
response instead of hitting a live endpoint:

```bash
python3 scripts/nexus_lane_smoke.py \
  --lifecycle-file fixtures/nexus/lanes/status_ready.json \
  --metrics-file fixtures/nexus/lanes/metrics_ready.prom \
  --lane-alias core \
  --lane-alias payments \
  --expected-lane-count 3 \
  --min-da-quorum 0.95 \
  --max-oracle-staleness 75 \
  --expected-oracle-twap 60 \
  --oracle-twap-tolerance 5 \
  --max-oracle-haircut-bps 75 \
  --min-settlement-buffer 0.25 \
  --min-block-height 1000 \
  --max-finality-lag 4 \
  --max-settlement-backlog 0.5 \
  --max-headroom-events 0 \
  --min-teu-capacity 64 \
  --max-teu-slot-commit-ratio 0.85 \
  --max-teu-deferrals 0 \
  --max-must-serve-truncations 0 \
  --max-slot-p95 1000 \
  --max-slot-p99 1100 \
  --min-slot-samples 10
```

The recorded fixtures under `fixtures/nexus/lanes/` mirror the artefacts
produced by the bootstrap helper so new manifests can be linted without
bespoke scripting. The `status_ready.json` fixture contains a Nexus lifecycle
payload. CI exercises the same flow via
`ci/check_nexus_lane_smoke.sh` and also runs `ci/check_nexus_lane_registry_bundle.sh`
(alias: `make check-nexus-lanes`) to prove the NX-7 smoke helper stays aligned with the published
payload format and to ensure bundle digests/overlays remain reproducible.

When a lane is renamed, capture the `nexus.lane.topology` telemetry events (for example with
`journalctl -u irohad -o json | jq 'select(.msg=="nexus.lane.topology")'`) and feed them back into
the smoke helper. The `--telemetry-file` flag accepts the newline-delimited log
and `--require-alias-migration old:new` asserts that a `alias_migrated` event recorded the rename:

```bash
python3 scripts/nexus_lane_smoke.py \
  --lifecycle-file fixtures/nexus/lanes/status_ready.json \
  --metrics-file fixtures/nexus/lanes/metrics_ready.prom \
  --telemetry-file fixtures/nexus/lanes/telemetry_alias_migrated.ndjson \
  --lane-alias payments \
  --lane-alias core \
  --expected-lane-count 3 \
  --min-da-quorum 0.95 \
  --max-oracle-staleness 75 \
  --expected-oracle-twap 60 \
  --oracle-twap-tolerance 5 \
  --max-oracle-haircut-bps 75 \
  --min-settlement-buffer 0.25 \
  --min-block-height 1000 \
  --max-finality-lag 4 \
  --max-settlement-backlog 0.5 \
  --max-headroom-events 0 \
  --max-slot-p95 1000 \
  --max-slot-p99 1100 \
  --min-slot-samples 10 \
  --require-alias-migration core:payments
```

The `telemetry_alias_migrated.ndjson` fixture bundles the canonical rename sample so CI can verify
the telemetry parsing path without contacting a live node.

## 6. Validator load tests (NX-7 evidence)

Roadmap **NX-7** requires lane operators to capture a reproducible validator load run before a new
lane is marked production ready. The goal is to stress the lane long enough to exercise slot
duration, settlement backlog, DA quorum, oracle, scheduler headroom, and TEU metrics, then archive
the result in a way that auditors can replay without bespoke tooling. The new
`scripts/nexus_lane_load_test.py` helper stitches the smoke checks, slot-duration gating, and slot
bundle manifest into one artefact set so load runs can be published directly to governance tickets.

### 6.1 Workload preparation

1. Record the lane configuration the run exercises: the committed `sumeragi_lane_policy`
   and the lane records of `GET /v1/sumeragi/lanes` ([Sumeragi lanes](sumeragi_lanes.md)),
   together with the recorded lane catalog (`LaneLifecycleStatusV1`) the smoke checks read.
2. Baseline the lane before the run:

   ```bash
   python3 scripts/nexus_lane_smoke.py \
     --lifecycle-file artifacts/nexus/lanes/nexus_lifecycle.json \
     --metrics-url https://torii.example.com/metrics \
     --lane-alias payments \
     --expected-lane-count 3 \
     --min-block-height 50000 \
     --max-finality-lag 4 \
     --max-settlement-backlog 0.5 \
     --min-settlement-buffer 0.25 \
     --max-slot-p95 1000 \
     --max-slot-p99 1100 \
     --min-slot-samples 50 \
     --insecure \
     > artifacts/nexus/load/payments-2026q2/smoke_before.log
   ```

   Keep the stdout/stderr in the run directory so the smoke thresholds are auditable.
3. Capture the telemetry log that will later feed `--telemetry-file` (alias migration evidence) and
   `validate_nexus_telemetry_pack.py`:

   ```bash
   journalctl -u irohad -o json \
     --since "2026-05-10T09:00:00Z" \
     --until "2026-05-10T11:00:00Z" \
     > artifacts/nexus/load/payments-2026q2/nexus.lane.topology.ndjson
   ```

4. Start the lane workload (k6 profile, replay harness, or the federation-wide ingestion tests) and
   keep the workload seed + slot range handy; the metadata is consumed by the telemetry manifest
   validator in §6.3.

5. Package the load-run evidence with the new helper. Supply the captured
   lifecycle/metrics/telemetry payloads, the lane aliases, and any
   alias-migration events that should appear in telemetry. The helper writes
   `smoke.log`, `slot_summary.json`, a slot bundle manifest, and
   `load_test_manifest.json` tying everything together for governance review:

   ```bash
   python3 scripts/nexus_lane_load_test.py \
     --lifecycle-file artifacts/nexus/load/payments-2026q2/nexus_lifecycle.json \
     --metrics-file artifacts/nexus/load/payments-2026q2/metrics.prom \
     --telemetry-file artifacts/nexus/load/payments-2026q2/nexus.lane.topology.ndjson \
     --lane-alias payments \
     --lane-alias core \
     --expected-lane-count 3 \
     --slot-range 81200-81600 \
     --workload-seed NX7-PAYMENTS-2026Q2 \
     --require-alias-migration core:payments \
     --out-dir artifacts/nexus/load/payments-2026q2
   ```

   The command enforces the same DA quorum, oracle, settlement buffer, TEU, and slot-duration gates
   used elsewhere in this guide and produces a ready-to-attach manifest without bespoke scripting.

### 6.2 Instrumented run

While the workload is saturating the lane:

1. Snapshot lifecycle, authoritative consensus status, operational diagnostics,
   and metrics separately:

   ```bash
   curl -sS https://torii.example.com/v1/nexus/lifecycle \
     > artifacts/nexus/load/payments-2026q2/nexus_lifecycle.json
   iroha --operator-private-key-file /run/secrets/iroha/operator.key \
     --output-format json ops sumeragi status \
     > artifacts/nexus/load/payments-2026q2/sumeragi_status.json
   iroha --operator-private-key-file /run/secrets/iroha/operator.key \
     --output-format json ops sumeragi diagnostics \
     > artifacts/nexus/load/payments-2026q2/sumeragi_diagnostics.json
   curl -sS https://torii.example.com/metrics \
     > artifacts/nexus/load/payments-2026q2/metrics.prom
   ```

   The operator key path is an absolute runtime-only secret and the CLI binds
   each one-shot request to the exact `network_id` in its client configuration;
   it does not reuse the account signer or follow redirects.

   `nexus_lane_smoke.py` consumes the lifecycle payload. The status snapshot is
   the authoritative `SumeragiStatus`; diagnostics contain the
   non-authoritative lane, Native participant-application, and autonomous
   execution evidence. Do not substitute one payload for another.

2. Compute slot-duration quantiles and archive the summary:

   ```bash
   python3 scripts/telemetry/check_slot_duration.py \
     artifacts/nexus/load/payments-2026q2/metrics.prom \
     --max-p95-ms 1000 \
     --max-p99-ms 1100 \
     --min-samples 200 \
     --json-out artifacts/nexus/load/payments-2026q2/slot_summary.json
   python3 scripts/telemetry/bundle_slot_artifacts.py \
     --metrics artifacts/nexus/load/payments-2026q2/metrics.prom \
     --summary artifacts/nexus/load/payments-2026q2/slot_summary.json \
     --out-dir artifacts/nexus/load/payments-2026q2/slot_bundle \
     --metadata lane=payments \
     --metadata workload_seed=NX7-PAYMENTS-2026Q2
   ```

3. Export the lane-governance snapshot as JSON + Parquet for long-term audits:

   ```bash
   cargo xtask nexus-lane-audit \
     --status artifacts/nexus/load/payments-2026q2/nexus_lifecycle.json \
     --json-out artifacts/nexus/load/payments-2026q2/lane_audit.json \
     --parquet-out artifacts/nexus/load/payments-2026q2/lane_audit.parquet \
     --captured-at 2026-05-10T10:15:00Z
   ```

   The JSON/Parquet snapshot now records TEU utilisation, scheduler trigger
   levels, RBC chunk/byte counters, and transaction graph statistics for each
   lane so the rollout evidence shows both backlog and execution pressure.
   The xtask's `--status` option is its retained CLI spelling; the input is the
   captured `/v1/nexus/lifecycle` document.

4. Run the smoke helper again at peak load so the thresholds are evaluated under stress (write the
   output to `smoke_during.log`) and re-run once the workload finishes (`smoke_after.log`).

### 6.3 Telemetry pack & governance manifest

The run directory must include a telemetry pack (`prometheus.tgz`, OTLP stream, structured logs, and
any workload harness output). Validate it and stamp the metadata that governance expects:

```bash
python3 scripts/telemetry/validate_nexus_telemetry_pack.py \
  artifacts/nexus/load/payments-2026q2 \
  --manifest-out artifacts/nexus/load/payments-2026q2/telemetry_manifest.json \
  --expected prometheus.tgz --expected otlp.ndjson \
  --expected torii_structured_logs.jsonl --expected B4-RB-2026Q1.log \
  --slot-range 81200-81600 --require-slot-range \
  --workload-seed NX7-PAYMENTS-2026Q2 --require-workload-seed \
  --metadata lane=payments --metadata run=2026q2-rollout
```

Finally, attach the telemetry log captured earlier and require alias migration evidence when a lane
renames during the test:

```bash
python3 scripts/nexus_lane_smoke.py \
  --lifecycle-file artifacts/nexus/load/payments-2026q2/nexus_lifecycle.json \
  --metrics-file artifacts/nexus/load/payments-2026q2/metrics.prom \
  --telemetry-file artifacts/nexus/load/payments-2026q2/nexus.lane.topology.ndjson \
  --require-alias-migration core:payments \
  --lane-alias payments \
  --expected-lane-count 3 \
  --min-block-height 50000 \
  --max-finality-lag 4 \
  --max-slot-p95 1000 \
  --max-slot-p99 1100 \
  --min-slot-samples 200
```

Archive the following artefacts for the governance ticket:

- `smoke_before.log`, `smoke_during.log`, `smoke_after.log`
- `nexus_lifecycle.json`, `sumeragi_status.json`,
  `sumeragi_diagnostics.json`
- `metrics.prom`, `slot_summary.json`, `slot_bundle_manifest.json`
- `lane_audit.{json,parquet}`
- `telemetry_manifest.json` + pack contents (`prometheus.tgz`, `otlp.ndjson`, etc.)
- `nexus.lane.topology.ndjson` (or the relevant telemetry slice)

The run can now be referenced inside Space Directory manifests and governance trackers as the
canonical NX-7 load test for the lane.

This NX-7 onboarding/load packet is not the production multilane release
packet. The fresh unskipped four-peer suites, 10/10 13-peer global corridor
(twelve lane validators), the
two-hour fault soak, pinned-hardware one-versus-four-lane scaling runs,
SDK/formal evidence, and prescribed full-workspace build/test/strict-Clippy
checks remain separate open gates until their own artifacts pass.

## 7. Telemetry & governance follow-ups

- Update the lane dashboards (`dashboards/grafana/nexus_lanes.json` and related overlays) with the
  new lane id and metadata. The generated metadata keys (`contact`, `channel`, `runbook`, etc.) make
  it simple to pre-fill labels.
- Wire PagerDuty/Alertmanager rules for the new lane before enabling admission. The `summary.json`
  next-steps array mirrors the checklist in `specs/nexus_operations.md`.
- Archive the lane registry bundle separately from any Space Directory publication evidence.
- Follow `specs/sora_nexus_operator_onboarding.md` for smoke tests (FindNetworkStatus, Torii
  reachability) and capture the evidence with the artefact set produced above.
