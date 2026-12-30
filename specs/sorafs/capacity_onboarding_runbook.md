---
title: SoraFS Capacity Onboarding & Exit Runbook
summary: Step-by-step workflow for staging provider declarations and retirements required by roadmap item SF-2c.
---

# SoraFS Capacity Onboarding & Exit Runbook

Roadmap item **SF-2c** asks every provider onboarding or exit request to ship a
repeatable packet of artefacts so governance, treasury, and SRE reviewers can
trace the decision. This runbook codifies the workflow referenced by
`roadmap.md` and the capacity marketplace validation checklist
(`specs/sorafs/reports/capacity_marketplace_validation.md`). Follow it for
every new provider admission, renewal, or retirement.

## Roles & Pre-flight Requirements

| Role | Responsibilities | Required artefacts |
|------|------------------|--------------------|
| Provider | Draft `CapacityDeclarationV1` spec, capture hardware inventory, supply attestation bundles if mandated by `specs/sorafs/provider_admission_policy.md`. | `specs/<provider>.json`, hardware affidavit, contact roll. |
| Storage WG reviewer | Validate schema, run CLI regression, cross-check stake and chunker profile metadata. | CLI logs, `sorafs_manifest_builder` outputs, signed review note. |
| Governance council | Approve final declaration, record vote ID, and track override/penalty hooks. | Council ballot ID, incident log link. |
| Treasury/SRE | Confirm dashboards and quota entries, archive reconciliation/export hashes, verify alerts. | Grafana screenshots, `/v1/sorafs/capacity/state` dump, Alertmanager silence log if used. |

Pre-flight checklist:

1. Provider appears on the vetted list from SF-2b admission (else reject).
2. Required keys exist in the provider registry (`iroha_torii` →
   `/v1/sorafs/providers`).
3. Provider advertises the chunker profiles referenced in the declaration.
4. Treasury confirms a reserve account exists for the expected staking tier.

## Onboarding Workflow

### 1. Prepare the declaration bundle

Create `specs/providers/acme.json` for the example below or substitute your own
spec path. Mirror the canonical schema (see
`crates/sorafs_car/tests/fixtures/capacity_cli/spec.json`). Each spec must include a
deterministic `provider_id_hex`, `chunker_commitments`, stake pointer, per-lane
caps, and SLA contact information. Generate the canonical payloads via the CLI
helper. For ledger admission, metadata must include `sorafs.owner_account_id`
with the admitted owner's exact canonical account text and `sorafs.storage_class`
with one of `hot`, `warm`, or `cold`; the CLI test fixture demonstrates encoding,
not a registered provider:

```bash
mkdir -p artifacts/sorafs/providers/acme
sorafs_manifest_builder capacity declaration \
  --spec=specs/providers/acme.json \
  --json-out=artifacts/sorafs/providers/acme/declaration.json \
  --norito-out=artifacts/sorafs/providers/acme/declaration.to \
  --base64-out=artifacts/sorafs/providers/acme/declaration.b64
```

This command validates the schema locally. Its JSON summary contains only
`declaration_b64`; provider metadata and validity remain inside the canonical
declaration, and execution records the consensus registration time. No separate
record window, epoch override or signing credential is accepted. Store stdout/stderr in
`artifacts/sorafs/providers/acme/manifest_builder.log`.

### 2. Run admission smoke tests

Before sending the payload to Torii, re-run the CLI regression to prove the
validator is deterministic:

```bash
cargo test -p sorafs_car --features cli,dev-tools,da_harness --test sorafs_car_integration capacity_cli::capacity_declaration
```

Attach the resulting `test-stdout.txt` to the onboarding packet. Reviewers use
the log to confirm the template exercises the same code paths that Torii
invokes.

### 3. Submit to Torii and capture responses

Prepare the canonical registration instruction and submit it with the configured
authorized account through the ordinary signed transaction path:

```bash
iroha app sorafs toolkit instruction capacity-declaration \
  --summary artifacts/sorafs/providers/acme/declaration.json \
  > artifacts/sorafs/providers/acme/instruction.json
iroha tx stdin \
  < artifacts/sorafs/providers/acme/instruction.json
```

If governance approval is required, retain the prepared instruction until that
approval is finalized. Capture the committed transaction hash and finalized
registration record for the release ticket; a submission response alone does
not establish registration.

### 4. Verify registry state and publish evidence

After Torii accepts the declaration, export a state snapshot and the
governance-friendly JSON by calling:

```bash
curl -sS "$TORII/v1/sorafs/capacity/state" \
  | jq '.providers[] | select(.provider_id_hex=="0xACME...")' \
  > artifacts/sorafs/providers/acme/state_record.json
```

Confirm that `capacity_gib`, `chunker_profiles[*].handle`, and `stake_pointer`
match the original spec. Cross-check the provider’s entry on the
`sorafs_capacity_health` Grafana board (`dashboards/grafana/sorafs_capacity_health.json`).
Take a screenshot with the timestamp visible and archive it alongside the JSON
dump so SRE can prove telemetry coverage.

### 5. Governance & treasury hand-off

1. Governance creates a ballot referencing the payload hash and records the
   vote outcome in the signed onboarding packet for that change.
2. Treasury annotates the nightly reconciliation output produced by
   `scripts/telemetry/capacity_reconcile.py --snapshot … --ledger …` with the provider ID
   so payout reviewers can trace the first rent accrual and Alertmanager gating.
3. Support/SRE link the packet and Grafana capture in the operations log
   for the deployment.

## Exit / Retirement Workflow

1. **Drain assignments.** Run `iroha app sorafs replication list --status active \
   --provider-id <hex>` until no manifest references remain. Queue reassignment
   ballots for any stragglers before approving retirement.
2. **Publish final telemetry.** Use `sorafs_manifest_builder capacity telemetry` to
   generate the final snapshot and submit it via
   `POST /v1/sorafs/capacity/telemetry`. Record the response and ensure the
   provider’s row in `/v1/sorafs/capacity/state` moves to `status="retiring"` or
   `"inactive"`.
3. **Revoke access.** Remove the provider’s credentials from advert
   distribution, revoke OAuth/API tokens, and rotate any shared secret material.
4. **Archive artefacts.** Store the telemetry request/response, final state
   snapshot, Grafana screenshot, and the strike/approval IDs inside
   `fixtures/documentation/sorafs_capacity_marketplace_validation/<date>_exit_signoff.md`.

Running the exit checklist once per release candidate satisfies the smoke test
requirement in `roadmap.md` and the GA acceptance criteria in
`specs/sorafs/storage_capacity_marketplace.md`.

## Evidence & Storage Layout

Maintain the following structure (hashes captured via `b2sum`) for every
provider packet:

```
artifacts/sorafs/providers/<provider>/
  declaration.json
  declaration.to
  declaration.b64
  request.json
  declare_response.json
  state_record.json
  telemetry_final.json              # exit only
  grafana_capacity_health_<ts>.png
  manifest_builder.log
  tests/capacity_cli.log
fixtures/documentation/sorafs_capacity_marketplace_validation/
  YYYY-MM-DD_<provider>_{onboarding,exit}_signoff.md
```

Signoff files include hashes for every artefact plus links to Alertmanager
silence entries or incident numbers. Treasury and governance rely on these
hashes when approving payouts or slashing requests.

## Role-Based Review Matrix

| Phase | Storage WG | Governance | Treasury/SRE |
|-------|------------|------------|---------------|
| Spec validation | Check schema, run CLI test, confirm chunker profiles | — | — |
| Torii submission | Monitor `/v1/sorafs/capacity/state`, update ops log | Record ballot ID, attach vote artefact | Watch Grafana and alert rules, capture reconciliation logs |
| Exit | Verify reassignment + telemetry, compile packet | Approve retirement & link dispute log | Confirm dashboards drop provider, archive payout audit |

Keep this matrix beside the release checklist; auditors expect to see the owner
names and timestamps filled in for each onboarding or exit wave.

_Last updated: 2026-02-11_
