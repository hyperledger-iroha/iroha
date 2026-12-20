---
title: Elastic Lane Provisioning (NX-7)
sidebar_label: Elastic Lane Provisioning
description: Bootstrap workflow for creating Nexus lane manifests, catalog entries, and rollout evidence.
---

# Elastic Lane Provisioning Toolkit (NX-7)

> **Roadmap item:** NX-7 — Elastic lane provisioning tooling  
> **Status:** Tooling complete — generates manifests, catalog snippets, Norito payloads, smoke tests,
> and the load-test bundle helper now stitches slot latency gating + evidence manifests so validator
> load runs can be published without bespoke scripting.

Each data space owns its validator cohort and governance policy. Use
`scripts/nexus_lane_bootstrap.sh` to prepare a lane governance manifest, catalog
entries, and rollout evidence for the owning data space.

## 1. Prerequisites

1. Governance approval for the lane alias, owning data space, that data space's
   validator cohort and fault tolerance (`f`), and the lane settlement policy.
2. A finalized list of validator account and peer ID pairs for the owning data space and a
   protected namespace list for the lane. In the V1 manifest layout, every
   lane in one data space must project the same validator cohort and quorum.
3. Access to the node configuration repository so you can append the generated snippets.
4. Paths for the lane manifest registry (see `nexus.registry.manifest_directory` and
   `cache_directory`).
5. Telemetry contacts/PagerDuty handles for the lane so alerts can be wired as soon as the lane
   comes online.

## 2. Generate lane artefacts

Run the helper from the repository root. Set `PAYMENTS_DATA_SPACE_HASH` to
the approved 32-byte manifest hash for the payments data space and
`PAYMENTS_VALIDATORS` to the file of account and peer ID pairs for its
four validators. For optional Space Directory encoding, set
`PAYMENTS_CAPABILITY_JSON` to a separate `AssetPermissionManifest` for the same
data space. Omit both encoding flags when preparing only the lane configuration.

```bash
scripts/nexus_lane_bootstrap.sh \
  --lane-alias payments \
  --lane-id 3 \
  --dataspace-alias payments \
  --dataspace-hash "$PAYMENTS_DATA_SPACE_HASH" \
  --governance-module parliament \
  --settlement-handle xor_global \
  --validators-file "$PAYMENTS_VALIDATORS" \
  --quorum 3 \
  --protected-namespace payments \
  --description "High-throughput interbank payments lane" \
  --dataspace-description "Payments data space" \
  --route-instruction finance::pacs008 \
  --encode-space-directory "$PAYMENTS_CAPABILITY_JSON" \
  --space-directory-out payments.capability.to \
  --telemetry-contact payments-ops@sora.org \
  --output-dir artifacts/nexus/payments_lane
```

Key flags:

- `--lane-id` must match the new entry’s index in `nexus.lane_catalog`.
- Supply `--dataspace-hash` as 64 hex characters for every data space except
  `universal`, which reserves ID 0 and permits omitting the hash.
  `DataSpaceId::from_hash` reads the first eight bytes as a little-endian
  unsigned integer. The summary records that ID and the TOML preserves the
  full hash for the node to derive it. An optional `--dataspace-id` must
  match. Reuse the same alias and hash for lanes sharing a data space.
- Repeat `--validator ACCOUNT_ID PEER_ID` or use `--validators-file` with one
  whitespace-separated pair per line. Each account and peer must be unique.
- `--route-instruction` / `--route-account` emit ready-to-paste routing rules.
- `--metadata key=value` (or `--telemetry-contact/channel/runbook`) capture runbook contacts so
  dashboards immediately list the right owners.
- `--allow-runtime-upgrades` + `--runtime-upgrade-*` add the runtime-upgrade hook to the manifest
  when the lane requires extended operator controls.
- `--encode-space-directory CAPABILITY_JSON` passes the UAID capability manifest
  to `cargo xtask space-directory encode`. Its `dataspace` must match the selected
  data space. Relative `--space-directory-out` paths resolve under `--output-dir`.

The script produces three artefacts inside the `--output-dir` (defaults to the current directory),
plus an optional fourth when encoding is enabled:

1. `<slug>.manifest.json` — lane manifest containing the validator quorum, protected namespaces, and
   optional runtime-upgrade hook metadata.
2. `<slug>.catalog.toml` — a TOML snippet with `[[nexus.lane_catalog]]`, a
   candidate `[[nexus.dataspace_catalog]]`, and any requested routing rules.
   Omit or merge the candidate data space entry when binding the lane to an
   existing data space. For a new data space, ensure
   `fault_tolerance` sizes its consensus/relay committee (`3f+1`) and archive
   evidence of the distinct deployed cohort.
3. `<slug>.summary.json` — audit summary describing the geometry (slug, segments, metadata) plus the
   required rollout steps. When encoding is requested, `space_directory_encode.command`
   records a replayable command. `executed` becomes true only after the encoder
   succeeds and the helper installs its output. A dry run leaves it false.
4. `<slug>.manifest.to` (or `--space-directory-out`) — optional encoded UAID
   capability manifest for Space Directory publication.

Use `--dry-run` to preview the summary and snippet without writing files, and `--force` to overwrite
existing artefacts.

## 3. Apply the changes

1. Copy the manifest JSON into the configured `nexus.registry.manifest_directory` (and into the cache
   directory if the registry mirrors remote bundles). Commit the file if manifests are versioned in
   your configuration repo.
2. Append the catalog snippet to `config/config.toml` (or the appropriate `config.d/*.toml`). Ensure
   `nexus.lane_count` is at least `lane_id + 1`, and update any `nexus.routing_policy.rules` that
   should point at the new lane.
3. If the rollout includes an approved capability grant, submit its separate
   payload with `iroha app space-directory manifest publish --manifest <capability.to>`.
   The generated lane JSON belongs in the governance registry.
4. Run `iroha3d --sora --config path/to/config.toml --trace-config` and archive the trace output in
   the rollout ticket. This proves the new geometry matches the generated slug/kura segments.
5. Restart the validators assigned to the lane once the manifest/catalog changes are deployed. Keep
   the summary JSON in the ticket for future audits.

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
  --module name=parliament,module_type=parliament,param.quorum=2 \
  --bundle-out artifacts/nexus/payments_lane/registry_bundle.tar.gz
```

Results:

1. `manifests/<slug>.manifest.json` — copy these into `nexus.registry.manifest_directory`.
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
scripts/nexus_lane_smoke.py \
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

Add `--insecure` when testing self-signed environments. The script exits non-zero if the lane is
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
`scripts/telemetry/bundle_slot_artifacts.py --metrics <metrics.prom> --summary artifacts/nx18/slot_summary.json --out-dir artifacts/nx18`.
The helper copies both artefacts into `artifacts/nx18/` and emits `slot_bundle_manifest.json`
with SHA-256 digests so the NX-18 evidence bundle contains exactly what the gate evaluated.

For air-gapped validations (or CI) you can replay a captured Nexus lifecycle
response instead of hitting a live endpoint:

```bash
scripts/nexus_lane_smoke.py \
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
scripts/nexus_lane_smoke.py \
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
   scripts/nexus_lane_smoke.py \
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
   scripts/nexus_lane_load_test.py \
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
   scripts/telemetry/check_slot_duration.py \
     artifacts/nexus/load/payments-2026q2/metrics.prom \
     --max-p95-ms 1000 \
     --max-p99-ms 1100 \
     --min-samples 200 \
     --json-out artifacts/nexus/load/payments-2026q2/slot_summary.json
   scripts/telemetry/bundle_slot_artifacts.py \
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
scripts/telemetry/validate_nexus_telemetry_pack.py \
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
scripts/nexus_lane_smoke.py \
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

## 8. Dry-run example

To preview the artefacts without writing files:

```bash
scripts/nexus_lane_bootstrap.sh \
  --lane-alias payments \
  --lane-id 3 \
  --dataspace-alias payments \
  --dataspace-hash "$PAYMENTS_DATA_SPACE_HASH" \
  --governance-module parliament \
  --settlement-handle xor_global \
  --validators-file "$PAYMENTS_VALIDATORS" \
  --quorum 3 \
  --dry-run
```

The command prints the JSON summary and the TOML snippet to stdout, allowing quick iteration during
planning.

---

For additional context see:

- `specs/nexus_operations.md` — operational checklist and telemetry requirements.
- `specs/sora_nexus_operator_onboarding.md` — detailed onboarding flow that references the
  new helper.
- `specs/nexus_lanes.md` — lane geometry, slugs, and storage layout used by the tool.
