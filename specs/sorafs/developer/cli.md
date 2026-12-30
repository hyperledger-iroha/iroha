---
title: SoraFS CLI Cookbook
summary: Task-oriented cookbook for the `sorafs_cli` command surface.
---

# CLI Cookbook

The consolidated `sorafs_cli` surface (crate `sorafs_orchestrator`)
exposes every step required to prepare SoraFS artefacts. This page highlights
common workflows and links to deeper references.

## Package payloads

Use `car pack` to produce deterministic CAR archives and chunk plans. The
command automatically selects the SF-1 chunker unless a handle is provided.

```bash
sorafs_cli car pack \
  --input=fixtures/video.mp4 \
  --car-out=artifacts/video.car \
  --plan-out=artifacts/video.plan.json \
  --summary-out=artifacts/video.car.json
```

- Default chunker handle: `sorafs.sf1@1.0.0`.
- When dealing with directories, the CLI walks entries in lexicographic order so
  checksums remain stable across systems.
- The JSON summary includes payload digests, per-chunk metadata, and the root
  CID recognised by the registry and orchestrator.

## Construct manifests

Set `RETENTION_EPOCH` to the reviewed positive retention deadline in Unix seconds.
Reuse that exact value when reproducing an artifact. Native registration requires
it to be later than the finalized submission time plus 24 hours; allow additional
time for submission and finality.

```bash
sorafs_cli manifest build \
  --summary=artifacts/video.car.json \
  --pin-min-replicas=4 \
  --pin-storage-class=hot \
  --pin-retention-epoch="${RETENTION_EPOCH:?set the reviewed Unix-seconds deadline}" \
  --manifest-out=artifacts/video.manifest.to \
  --manifest-json-out=artifacts/video.manifest.json
```

- `--pin-*` options map directly to `PinPolicy` fields in
  `sorafs_manifest::ManifestBuilder`.
- Provide `--chunk-plan` when you want the CLI to recompute the SHA3 chunk
  digest before submission; otherwise it reuses the digest embedded in the
  summary.
- The JSON output mirrors the Norito payload for easier diffing in code reviews.

## Authenticate release artifacts

```bash
scripts/release_sorafs_cli.sh \
  --manifest artifacts/release/release_manifest.json \
  --external-signer /run/sorafs-release/ed25519-sign \
  --signing-public-key /run/sorafs-release/release.ed25519.pub \
  --trusted-signing-fingerprint "$REVIEWED_SIGNER_SHA256" \
  --release-manifest-verifier /opt/iroha/bin/iroha \
  --trusted-release-manifest-verifier-sha256 "$REVIEWED_VERIFIER_SHA256"
```

- Release authenticity applies to the canonical aggregate release manifest, not
  an individual content `.to` manifest.
- The signer adapter uses `signing_provider=authenticated_external_signer`;
  private signing material remains runtime-only. Promotion additionally verifies
  signer authorization and the completed operation for the exact manifest.
- Iroha exposes no hardware-specific signer mode; the authenticated signer
  process boundary remains provider-neutral.
- The raw 32-byte public key, reviewed fingerprint, native verifier path, and
  reviewed verifier SHA256 are all mandatory. Cosign/OIDC remains a separate
  provenance layer.

## Submit manifests to Torii

```bash
sorafs_cli manifest submit \
  --manifest=artifacts/video.manifest.to \
  --chunk-plan=artifacts/video.plan.json \
  --torii-url=https://gateway.example \
  --network-id="$IROHA_NETWORK_ID" \
  --authority="$IROHA_AUTHORITY" \
  --private-key-file="$IROHA_PRIVATE_KEY_FILE" \
  --alias-namespace=sora \
  --alias-name=video::launch \
  --alias-proof=fixtures/alias_proof.bin \
  --summary-out=artifacts/video.submit.json
```

- Performs Norito decoding for alias proofs and verifies they match the
  manifest digest before POSTing to Torii.
- Recomputes the chunk SHA3 digest from the plan to prevent mismatch attacks.
- Response summaries capture HTTP status, headers, and registry payloads for
  later auditing.

## Verify CAR contents and proofs

```bash
sorafs_cli proof verify \
  --manifest=artifacts/video.manifest.to \
  --car=artifacts/video.car \
  --summary-out=artifacts/video.verify.json
```

- Rebuilds the PoR tree and compares payload digests with the manifest summary.
- Captures counts and identifiers required when submitting replication proofs to
  governance.

## Stream proof telemetry

```bash
sorafs_cli proof stream \
  --manifest=artifacts/video.manifest.to \
  --gateway-url=https://gateway.example/v1/sorafs/proof/stream \
  --provider-id-hex="$SORAFS_PROVIDER_ID_HEX" \
  --samples=32 \
  --bearer-token-env=SORAFS_PROOF_BEARER_TOKEN \
  --summary-out=artifacts/video.proof_stream.json
```

- Emits NDJSON items for each streamed proof (replay disabled with
  `--emit-events=false`).
- PoR `--samples` defaults to `32` and must not exceed `500`; gateways reject
  oversized proof-stream requests before manifest lookup.
- Aggregates success/failure counts, latency histogram, and sampled failures in
  the summary JSON so dashboards can plot outcomes without scraping logs.
- Set `SORAFS_PROOF_BEARER_TOKEN` through a runtime secret injector. The CLI
  checks the approved pin and its finalized cursor before requesting proofs.
  A missing, invalid or failed row rejects the stream. See
  [proof streaming](../../sorafs_cli.md) for the protocol and evidence fields.

## Additional references

- `specs/sorafs_cli.md` — exhaustive flag documentation.
- `specs/sorafs_proof_streaming.md` — proof telemetry schema and Grafana
  dashboard template.
- `specs/sorafs/manifest_pipeline.md` — deep dive on chunking, manifest
  composition, and CAR handling.
