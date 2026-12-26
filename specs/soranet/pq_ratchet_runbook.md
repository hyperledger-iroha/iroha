---
title: SoraNet PQ Ratchet Fire Drill Runbook
summary: On-call rehearsal steps for promoting and demoting the staged PQ anonymity policy with deterministic telemetry validation.
---

## Purpose

This runbook guides the fire-drill sequence for SoraNet’s staged post-quantum
anonymity policy. Operators rehearse both promotion (Stage A → Stage B → Stage C)
and controlled demotion back to Stage B/A when PQ supply drops. The drill
validates telemetry hooks (`sorafs_orchestrator_policy_events_total`,
`sorafs_orchestrator_brownouts_total`, `sorafs_orchestrator_pq_ratio_*`) and
collects artefacts for the incident rehearsal log.

## Prerequisites

- Latest `sorafs_orchestrator` binary with capability-weighting (commit ≥ the
  drill reference shown in `specs/soranet/reports/pq_ratchet_validation.md`).
- Access to the Prometheus/Grafana stack shipping
  `dashboards/grafana/soranet_pq_ratchet.json`.
- Nominal guard directory snapshot. Export a copy prior to the drill:

```bash
iroha app sorafs guard-directory fetch \
  --url https://directory.soranet.dev/mainnet_snapshot.norito \
  --output ./artefacts/guard_directory_pre_drill.norito \
  --expected-snapshot-digest <snapshot-digest-hex>
```
  Obtain the exact snapshot digest from the independent governance channel, not
  from the download endpoint. The command authenticates that artefact, verifies
  every SRCv2 bundle, and checks the current validity window before persisting
  it.

- Capture the metadata and pre-stage issuer rotation artefacts with the CLI:

```bash
soranet-directory inspect \
  --snapshot ./artefacts/guard_directory_pre_drill.norito
soranet-directory rotate \
  --snapshot ./artefacts/guard_directory_pre_drill.norito \
  --expected-snapshot-digest <snapshot-digest-hex> \
  --out ./artefacts/guard_directory_post_drill.norito \
  --keys-out ./artefacts/guard_issuer_rotation --overwrite
```

  `soranet-directory inspect` is a structural diagnostic and does not
  authenticate the snapshot. Rotation does: it requires the exact digest from
  the independent governance channel and rejects a source outside its validity
  window at the current time. The result is a new publication with its own time and
  validity. Use `--at-unix` only to make the time of an approved ceremony explicit. `--keys-out` must name a new
  owner-private directory; the complete key bundle is durably published before
  the snapshot becomes visible, and a pre-publication snapshot failure rolls
  the bundle back. Retain both the ceremony time and the
  governance digest alongside the rotation artefacts.

- Change window approved by networking & observability on-call.

- The orchestrator file (`orchestrator.json` below) is the client-side JSON document that
  is passed with `--orchestrator-config`. No command edits it: change the field in the file
  and restart the workload that reads it.

## Promotion Steps

1. **Stage Audit**  
   Record the starting stage:
   ```bash
   jq -r .anonymity_policy orchestrator.json
   ```
   Expect `anon-guard-pq` before promotion.

2. **Promote to Stage B (Majority PQ)**  
   Set `"anonymity_policy": "anon-majority-pq"` in the orchestrator file and restart.
   - Wait ≥5 minutes for manifests to refresh.
   - On Grafana: dashboard `SoraNet PQ Ratchet Drill` → confirm the
     “Policy Events” panel shows `outcome=met` for `stage=anon-majority-pq`.
   - Capture screenshot or panel JSON and attach to incident log.

3. **Promote to Stage C (Strict PQ)**  
   Set `"anonymity_policy": "anon-strict-pq"` in the orchestrator file and restart.
   - Verify `sorafs_orchestrator_pq_ratio_*` histograms trend to 1.0.
   - Confirm brownout counter remains flat; otherwise follow demotion steps.

## Demotion / Brownout Drill

1. **Induce Synthetic PQ Shortage**  
   Only in the playground: start the orchestrator with fewer PQ-capable providers than
   the stage needs. No command trims a guard directory or a guard cache, because a
   snapshot is authenticated as a whole. The automated test at the end of this runbook
   covers the same shortage without a network.

2. **Observe Brownout Telemetry**  
   - Dashboard: panel “Brownout Rate” spikes >0.
   - `promql`:  
     `sum(rate(sorafs_orchestrator_brownouts_total{region="$region"}[5m]))`
   - The fetch summary (`--json-out`) should report `anonymity_status="brownout"` with
     `anonymity_reason="missing_majority_pq"`.

3. **Demote to Stage B / Stage A**  
   Set `"anonymity_policy": "anon-majority-pq"` in the orchestrator file and restart.
   If PQ supply is still insufficient, demote to `anon-guard-pq`. The drill
   completes once brownout counters settle and promotions can be reapplied.

4. **Restore Guard Directory**  
   Authenticate the snapshot from before the drill, then start the orchestrator with it
   (`--guard-directory` and `--guard-directory-digest`):
   ```bash
   iroha app sorafs guard-directory verify \
     --path ./artefacts/guard_directory_pre_drill.norito \
     --expected-snapshot-digest <snapshot-digest-hex>
   ```
   A snapshot whose validity window has passed is refused; fetch the current one instead.

## Telemetry & Artefacts

- **Dashboard**: `dashboards/grafana/soranet_pq_ratchet.json`
- **Prometheus Alerts**: Ensure `sorafs_orchestrator_policy_events_total` brownout alert stays below configured SLO (<5% / 10 min).
- **Incident Log**: Append the captured telemetry snippets and operator notes to the drill log (`logs/pq_fire_drill.log` below).
- **Signed Capture**: Use `cargo xtask soranet-rollout-capture` to copy the drill log and scoreboard into
  `artifacts/soranet_pq_rollout/<timestamp>/`, compute BLAKE3 digests, and produce a signed
  `rollout_capture.json`. Example:
  ```
  cargo xtask soranet-rollout-capture \
    --log logs/pq_fire_drill.log \
    --artifact kind=scoreboard,path=artifacts/canary.scoreboard.json \
    --artifact kind=fetch-summary,path=artifacts/canary.fetch.json \
    --key secrets/pq_rollout_signing_ed25519.hex \
    --phase ramp \
    --label "drill-2026-02-21"
  ```
  Attach the generated metadata and signature to the governance packet.

## Rollback

If the drill uncovers real PQ shortages, remain on Stage A, notify the
Networking TL, and attach the collected metrics plus guard directory diffs to
the incident tracker. Use the guard directory export captured earlier to
restore normal service.

---
1. `cargo test -p sorafs_orchestrator pq_ratchet_fire_drill_records_metrics` provides the synthetic validation backing this drill.
