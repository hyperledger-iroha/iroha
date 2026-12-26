---
title: "SoraFS manifest CLI end-to-end example"
---

# SoraFS manifest CLI end-to-end example

Run the first three steps in the same Bash session from the repository root.
They use the [201-byte CI payload](../../../fixtures/sorafs_manifest/ci_sample/payload.txt),
the Rust workspace and OpenSSL. They require no running node. The final section
describes a separate, authorized registry operation.

## 1. Build the signed manifest and CAR

Use a fresh output directory and a disposable Ed25519 seed for this local
exercise. The builder reads exactly 32 raw bytes from an owner-only file and
rejects symlinks in its path. The subshell removes the seed on exit.

```bash
sample=fixtures/sorafs_manifest/ci_sample
out=$(mktemp -d) &&
out=$(cd "$out" && pwd -P) &&
(
  set -eu
  umask 077
  trap 'rm -f "$out/council.seed"' EXIT
  openssl rand -out "$out/council.seed" 32
  cargo run -p sorafs_car --features cli --bin sorafs_manifest_builder -- \
    "$sample/payload.txt" \
    --chunker-profile=sorafs.sf1@1.0.0 --retention-epoch=86400 \
    --council-signing-key-file="$out/council.seed" \
    --plan="$sample/chunk_plan.json" \
    --car-digest=ae5bb8b4a865ad70cbc10cbfebf5e401c5f50d94daf566bceba915c9133c71b7 \
    --car-size=576 --dag-codec=0x71 \
    --root-cid=01711f20afa75d37145ffadc47028831f40f884dd75630d4dc633e5661369db9c7a0d3f0 \
    --manifest-out="$out/manifest.to" \
    --manifest-signatures-out="$out/approval.json" \
    --car-out="$out/payload.car" --chunk-fetch-plan-out="$out/plan.json" \
    --por-proof=0:0:0 --por-proof-out="$out/proof.json" \
    --json-out="$out/build.json"
  cmp "$sample/payload.car" "$out/payload.car"
)
```

The [CAR summary](../../../fixtures/sorafs_manifest/ci_sample/car_summary.json)
records the size, root CID and BLAKE3 digest of the entire CARv2 archive.
The [fetch plan](../../../fixtures/sorafs_manifest/ci_sample/chunk_plan.json)
commits to the raw payload and its ordered chunk ranges. The builder checks
both sets of expectations. Stop if any command fails.

The embedded council signature covers the digest of the manifest with its
signature list removed. The separate approval in `approval.json` signs the
final manifest digest. The disposable key changes the signed manifest on
each run. It has no authority on a deployed network.

## 2. Verify a proof of retrievability

Rebuild the chunk store from the original payload and verify the builder's
proof for chunk 0, segment 0, leaf 0 against the resulting tree root.

```bash
cargo run -p sorafs_car --features cli,dev-tools --bin sorafs_manifest_chunk_store -- \
  --profile=sorafs.sf1@1.0.0 --por-proof-verify="$out/proof.json" \
  --json-out="$out/store.json" --por-json-out="$out/tree.json" \
  "$sample/payload.txt"
```

A successful check reports `"por_proof_verified": true` in `store.json`.

## 3. Reassemble the payload

The local provider serves raw payload bytes. Fetch offsets refer to those
bytes, while the CAR includes additional headers, blocks and an index.
This fixture has one chunk. Use a larger payload with separate provider
copies to exercise scheduling across multiple providers.

```bash
cargo run -p sorafs_car --features cli --bin sorafs_fetch -- \
  --plan="$out/plan.json" --manifest="$out/manifest.to" \
  --provider=primary="$sample/payload.txt" --allow-implicit-provider-metadata \
  --output="$out/assembled.txt" --chunk-receipts-out="$out/receipts.json" \
  --json-out="$out/fetch.json" &&
  cmp "$sample/payload.txt" "$out/assembled.txt"
```

The manifest lets the fetcher validate the plan and reconstruct the CAR
commitments. The final comparison checks every recovered payload byte.
Keep the reports in `$out` for inspection or remove the temporary outputs
after the rehearsal.

## Register a separately authorized manifest

Registration submits a fee-paying transaction. Use a configured `iroha`
client for the intended network, a funded account and a canonical manifest
that meets the network's pin policy. Its retention epoch must be later
than the submission block's Unix timestamp in seconds. The fixture's
`86400` is only for local replay. Set `RELEASE_MANIFEST` to the artifact
path and `MANIFEST_DIGEST`
to its final 64-character lowercase hexadecimal digest. Keep the disposable
fixture and its approval local.

```bash
iroha --fee-payer authority app sorafs pin register --manifest "$RELEASE_MANIFEST"
iroha app sorafs pin show --digest "$MANIFEST_DIGEST"
```

Check the registry status after the transaction commits. If council approval
is required, the pin starts in `Pending`. A separate `ApprovePinManifest`
instruction must carry the council envelope for the registered digest.
Otherwise the pin starts in `Approved`. Retain the manifest, CAR, fetch
plan and approval evidence with the release records. The
[migration ledger](../../sorafs/migration_ledger.md) tracks rollout milestones.
