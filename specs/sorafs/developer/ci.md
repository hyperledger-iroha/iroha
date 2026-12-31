---
title: CI Recipes
summary: Use the SoraFS CLI in CI and hand release artifacts to governed Ed25519 signing.
---

> Public and in-depth documentation is maintained in the sibling
> `iroha-docs` repository and published at <https://docs.iroha.tech/>.

# CI Recipes

SoraFS pipelines benefit from deterministic chunking, manifest construction,
and proof verification. The `sorafs_cli` command surface keeps those steps
portable across CI providers. Release authenticity is a separate aggregate
manifest step backed by `signing_provider=authenticated_external_signer`, a
governed Ed25519 public key and a pinned native verifier. Promotion additionally
requires the signer's authorized purpose and completed-operation evidence.

Set `RETENTION_EPOCH` to the reviewed positive retention deadline in Unix seconds.
Reuse that exact value when reproducing an artifact. Native registration requires
it to be later than the finalized submission time plus 24 hours; allow additional
time for submission and finality.

CI supplies `RETENTION_EPOCH` as a reviewed job variable.

## GitHub Actions

```yaml
name: sorafs-artifacts

on:
  push:
    branches: [ main ]

jobs:
  build-and-publish:
    runs-on: ubuntu-latest
    permissions:
      contents: read
    env:
      RUSTFLAGS: "-C target-cpu=native"
      RETENTION_EPOCH: ${{ vars.SORAFS_RETENTION_EPOCH }}
    steps:
      - uses: actions/checkout@<reviewed-full-sha>
      - uses: actions-rs/toolchain@<reviewed-full-sha>
        with:
          profile: minimal
          toolchain: 1.99.1
      - name: Build CLI
        run: cargo install --locked --path crates/sorafs_orchestrator --bin sorafs_cli --debug
      - name: Pack payload and manifest
        run: |
          mkdir -p artifacts
          sorafs_cli car pack \
            --input=fixtures/site.tar.gz \
            --car-out=artifacts/site.car \
            --plan-out=artifacts/site.plan.json \
            --summary-out=artifacts/site.car.json
          sorafs_cli manifest build \
            --pin-retention-epoch="${RETENTION_EPOCH:?set the reviewed Unix-seconds deadline}" \
            --summary=artifacts/site.car.json \
            --manifest-out=artifacts/site.manifest.to
      - name: Submit manifest
        env:
          TORII_URL: https://gateway.example
          IROHA_NETWORK_ID: ${{ vars.IROHA_NETWORK_ID }}
          IROHA_AUTHORITY: ${{ vars.IROHA_AUTHORITY }}
          IROHA_PRIVATE_KEY: ${{ secrets.IROHA_PRIVATE_KEY }}
        run: |
          umask 077
          IROHA_PRIVATE_KEY_FILE=$(mktemp)
          trap 'rm -f "$IROHA_PRIVATE_KEY_FILE"' EXIT
          printf '%s' "$IROHA_PRIVATE_KEY" > "$IROHA_PRIVATE_KEY_FILE"
          unset IROHA_PRIVATE_KEY
          sorafs_cli manifest submit \
            --manifest=artifacts/site.manifest.to \
            --chunk-plan=artifacts/site.plan.json \
            --torii-url="$TORII_URL" \
            --network-id="$IROHA_NETWORK_ID" \
            --authority="$IROHA_AUTHORITY" \
            --private-key-file="$IROHA_PRIVATE_KEY_FILE" \
            --summary-out=artifacts/site.submit.json
      - name: Stream PoR proofs
        env:
          GATEWAY_URL: https://gateway.example/v1/sorafs/proof/stream
          SORAFS_PROOF_BEARER_TOKEN: ${{ secrets.SORAFS_PROOF_BEARER_TOKEN }}
          PROVIDER_ID_HEX: ${{ vars.SORAFS_PROVIDER_ID_HEX }}
        run: |
          sorafs_cli proof stream \
            --manifest=artifacts/site.manifest.to \
            --gateway-url="$GATEWAY_URL" \
            --provider-id-hex="$PROVIDER_ID_HEX" \
            --samples=64 \
            --bearer-token-env=SORAFS_PROOF_BEARER_TOKEN \
            --summary-out=artifacts/site.proof_stream.json
      - uses: actions/upload-artifact@<reviewed-full-sha>
        with:
          name: sorafs-artifacts
          path: artifacts/
```

Key points:

- Release signing keys are not exposed to this build-and-submit job.
- Artefacts (CAR, content manifest, and proof summaries) are uploaded for review.
- The job reuses the same Norito schemas used in production rollouts.

## GitLab CI

Configure `IROHA_PRIVATE_KEY_FILE` as a protected file variable. Supply the
publishing account in `IROHA_AUTHORITY` and the network identity in `IROHA_NETWORK_ID`.
`sorafs_cli` reads the key only from an absolute path to a file that the job
user alone can access (mode `0600` or `0400`, one hard link, no symbolic link)
and that holds the canonical key text with at most one trailing newline. If the
runner materializes the file variable with wider permissions, copy it into a
`umask 077` temporary file first, as the GitHub job above does.

```yaml
stages:
  - build
  - publish

variables:
  RUSTFLAGS: "-C target-cpu=native"

sorafs:build:
  stage: build
  image: rust:1.99.1
  script:
    - cargo install --locked --path crates/sorafs_orchestrator --bin sorafs_cli --debug
    - mkdir -p artifacts
    - sorafs_cli car pack --input=fixtures/site.tar.gz --car-out=artifacts/site.car --plan-out=artifacts/site.plan.json --summary-out=artifacts/site.car.json
    - sorafs_cli manifest build --pin-retention-epoch="${RETENTION_EPOCH:?set the reviewed Unix-seconds deadline}" --summary=artifacts/site.car.json --manifest-out=artifacts/site.manifest.to
  artifacts:
    paths:
      - artifacts/

sorafs:publish:
  stage: publish
  needs: ["sorafs:build"]
  image: rust:1.99.1
  script:
    - cargo install --locked --path crates/sorafs_orchestrator --bin sorafs_cli --debug
    - sorafs_cli manifest submit --manifest=artifacts/site.manifest.to --chunk-plan=artifacts/site.plan.json --torii-url="$TORII_URL" --network-id="$IROHA_NETWORK_ID" --authority="$IROHA_AUTHORITY" --private-key-file="$IROHA_PRIVATE_KEY_FILE" --summary-out=artifacts/site.submit.json
    - sorafs_cli proof verify --manifest=artifacts/site.manifest.to --car=artifacts/site.car --chunk-plan=artifacts/site.plan.json --summary-out=artifacts/site.verify.json
  artifacts:
    paths:
      - artifacts/
```

- Failure of any CLI step causes the pipeline to halt, preserving consistent
  artefacts.
- `IROHA_NETWORK_ID` must be the exact identity derived from the deployment's
  expected genesis-header hash. The submit command signs one native
  `RegisterPinManifest` transaction for that network; lifecycle event epochs
  are derived by consensus and have no CI override flag.

## Release authenticity job

After the release pipeline generates canonical `release_manifest.json`, run the
governed signing adapter on a protected runner:

```bash
scripts/release_sorafs_cli.sh \
  --manifest artifacts/release/release_manifest.json \
  --external-signer /run/sorafs-release/ed25519-sign \
  --signing-public-key /run/sorafs-release/release.ed25519.pub \
  --trusted-signing-fingerprint "$REVIEWED_SIGNER_SHA256" \
  --release-manifest-verifier /opt/iroha/bin/iroha \
  --trusted-release-manifest-verifier-sha256 "$REVIEWED_VERIFIER_SHA256"
```

The external signer is an authenticated adapter to the isolated software
signing service. The wrapper rejects missing inputs and verifies the exact raw
signature and key with the pinned native validator. OIDC/cosign attestations can
be added for provenance, but are not a substitute for this authentication step.
Iroha exposes no hardware-specific signer mode; the authenticated signer
process boundary remains provider-neutral.

## Additional resources

- End-to-end templates (includes Bash helpers, federated identity configuration,
  and clean-up steps): `fixtures/documentation/sorafs_ci.md`
- CLI reference covering every option: `specs/sorafs_cli.md`
- Governance/alias requirements prior to submission:
  `specs/sorafs/provider_admission_policy.md`
