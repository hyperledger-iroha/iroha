---
title: SoraFS Quickstart
summary: Walk through the minimal steps to package, submit, and validate SoraFS content.
---

# Quickstart

Developers can exercise the full SoraFS flow using the consolidated `sorafs_cli`
binary. The outline below mirrors the production pipeline while remaining
friendly to local experiments and CI smoke tests.

## 1. Install tooling

```bash
cargo install --path crates/sorafs_orchestrator --bin sorafs_cli
cargo install --path crates/iroha_cli/bins --bin iroha
```

Optional helpers:

- `cargo run -p sorafs_car --features cli --bin sorafs_fetch -- --help` — deterministic
  orchestrator simulator for multi-provider fetches.
- `cargo run -p sorafs_car --features cli --bin sorafs_manifest_builder -- --list-chunker-profiles` — profiles available to the [manifest builder](../manifest_pipeline.md).

## 2. Compile Kotodama and pack a CAR archive

```bash
# Compile Kotodama bytecode and capture a reproducible summary
mkdir -p artifacts
iroha app sorafs toolkit compile \
  --source crates/ivm/docs/examples/16_register_domain.ko \
  --bytecode-out artifacts/register_domain.to \
  --json-out artifacts/register_domain.summary.json

# Produce a CAR archive plus chunk plan for deterministic pinning
sorafs_cli car pack \
  --input=artifacts/register_domain.to \
  --chunker-handle=sorafs.sf1@1.0.0 \
  --car-out=artifacts/site.car \
  --plan-out=artifacts/site.chunk_plan.json \
  --summary-out=artifacts/site.car.json
```

The CLI writes pretty JSON summaries by default and mirrors the same payload
to `--summary-out` when supplied. Downstream CI can diff those summaries or feed
them into the manifest builder without parsing CAR bytes directly.

## 3. Build and submit a manifest

Set `RETENTION_EPOCH` to the reviewed positive retention deadline in Unix seconds.
Reuse that exact value when reproducing an artifact. Native registration requires
it to be later than the finalized submission time plus 24 hours; allow additional
time for submission and finality.

```bash
# Build a manifest from the CAR summary
sorafs_cli manifest build \
  --pin-retention-epoch="${RETENTION_EPOCH:?set the reviewed Unix-seconds deadline}" \
  --summary=artifacts/site.car.json \
  --pin-min-replicas=3 \
  --pin-storage-class=warm \
  --manifest-out=artifacts/site.manifest.to \
  --manifest-json-out=artifacts/site.manifest.json

# Submit the manifest to a Torii gateway
sorafs_cli manifest submit \
  --manifest=artifacts/site.manifest.to \
  --chunk-plan=artifacts/site.chunk_plan.json \
  --torii-url=https://gateway.local:8080 \
  --network-id="$IROHA_NETWORK_ID" \
  --authority="$IROHA_AUTHORITY" \
  --private-key-file="$IROHA_PRIVATE_KEY_FILE" \
  --summary-out=artifacts/site.submit.summary.json
```

See `specs/sorafs_cli.md` for a detailed breakdown of flags, chunker
handles, and signature handling.

## 4. Stream and verify proofs

```bash
# Fetch PoR samples from a gateway and emit aggregated metrics
sorafs_cli proof stream \
  --manifest=artifacts/site.manifest.to \
  --gateway-url=https://gateway.local/v1/sorafs/proof/stream \
  --provider-id-hex="$SORAFS_PROVIDER_ID_HEX" \
  --samples=64 \
  --bearer-token-env=SORAFS_PROOF_BEARER_TOKEN \
  --summary-out=artifacts/site.proof_stream.json

# Rebuild the PoR store locally to ensure CAR contents match the manifest
sorafs_cli proof verify \
  --manifest=artifacts/site.manifest.to \
  --car=artifacts/site.car \
  --summary-out=artifacts/site.proof_verify.json
```

The streaming summary exposes success/failure counts, latency quantiles, and a
sample of failing items. Use those values to power dashboards or CI thresholds.
Refer to `specs/sorafs_proof_streaming.md` for the schema and dashboard
templates.

## 5. Adopt the pipeline in CI/CD

- GitHub/GitLab recipes: `fixtures/documentation/sorafs_ci.md`
- CI-focused CLI notes: `specs/sorafs_ci_templates.md`

Both guides demonstrate manifest submission, proof verification, and artefact
archiving. Release authenticity is applied later to the aggregate release
manifest through `scripts/release_sorafs_cli.sh`; the governed raw Ed25519 key
and pinned native verifier are not part of the content-manifest CLI surface.
Extend the example workflows with environment-specific steps (stream token
provisioning, alias proofs, governance approvals) as needed.

## 6. Production considerations

After the basics work end-to-end:

- Apply the deployment checklist in `specs/sorafs/developer/deployment.md`.
- Enforce capability and policy checks using the operator guides under
  `specs/sorafs/runbooks/`.
- Enable telemetry exporters (`torii_sorafs_*` metrics) so observability matches
  SF-7 expectations.

Following this checklist yields reproducible manifests, signed artefacts, and
proof telemetry backed by the same Norito schemas used in production rollouts.
