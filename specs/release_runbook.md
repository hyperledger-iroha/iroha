# Iroha 3 Release Procedure

This is the repository-local procedure for producing the canonical Iroha 3
release artifacts. Iroha 3 has one product profile, `iroha3`, with mandatory
Nexus configuration. It does not prescribe a calendar, branch naming scheme,
upload destination, or approval hierarchy that is not encoded in this
repository.

Public installation and operator documentation belongs in the sibling
`iroha-docs` repository. This file stays here because it is coupled directly to
the release scripts, bundle metadata, and workflows.

## Automated boundary

The checked-in automation has distinct responsibilities:

| Surface | Current responsibility |
| --- | --- |
| `.github/workflows/workspace_release.yml` | Optional exact-SHA workspace CI evidence. It runs nightly, on `main`, on `v*` tags, by manual dispatch, and as a reusable workflow. Its jobs check formatting, build the workspace, build Rustdoc, run the workspace tests and compile-unit guard, collect coverage, and run strict Clippy. |
| `scripts/run_release_pipeline.py` | Local Iroha 3 coordinator. It builds from reviewed prebuilt binaries, produces bundle inventories and checksums, creates the aggregate manifest, optionally signs it through an external signer, and creates and validates a publication plan. |
| `.github/workflows/publish.yml` | Iroha 3 `v3*` container publication workflow. It is not the generic coordinator. |
| `.github/workflows/sorafs-cli-release.yml` | Separate SoraFS tooling/canonical CLI release workflow for `sorafs-cli-v*`. Its evidence does not certify the generic Iroha bundles. |
| `.github/workflows/mobile_sdk_artifacts.yml` | Separate mobile SDK artifact workflow. |

No checked-in workflow invokes `scripts/run_release_pipeline.py`. A local run
therefore stages release artifacts and a publication plan; it does not prove
that anything was uploaded, promoted, or released.

## 1. Fix the candidate identity

Choose one reviewed source commit, release version, and
`SOURCE_DATE_EPOCH`. Use a fresh checkout and a fresh output directory. The
coordinator rejects:

- a short or malformed source commit
- a source commit that differs from `git rev-parse HEAD`
- a version that differs from the version declared by the workspace
- an output directory for that version that already exists

Record the full source commit and epoch with the release evidence. Do not reuse
an output directory from an earlier attempt.

Review the release source inventory before changing its digest. For Kotodama
it includes the compiler, language, verifier, IVM, ABI and artifact admission
packages, the Lean mirror and toolchain inputs, and the threshold escrow
fixture. It also covers the FastPQ constants, Oracle fixtures, contract and
Sumeragi acceptance tests, and the four-validator harness and support code.
The inventory also covers the Lean Oracle price emitter, Kagami network
templates, shared compiler fixtures and the source and bytecode pairs in
`scripts/ivm_artifacts.tsv`. Review these inputs even when their Cargo
packages have no custom build script.
The mobile bridge source seal separately selects the external files used
by each package in its Apple and Android dependency graphs.
Validate the clean commit with
`python3 -B scripts/check_release_feature_graph.py --validate-source-commit "$(git rev-parse HEAD)"`
and run `python3 -B scripts/check_release_feature_graph.py` for the shipping
graphs. Retain both results along with the complete Git tree and lock digest.

An exact-SHA run of `.github/workflows/workspace_release.yml` is optional CI
evidence for the candidate. No successful full-workspace or regression result
is a prerequisite for building artifacts or deploying Taira, production, or any
other network. Retain the actual results when diagnostics are run; those results
do not authorize or block deployment.

## 2. Confirm the canonical release configuration

The release builders and coordinator produce only the `iroha3` product
profile. The coordinator fixes its configuration to `nexus`; there is no
network-to-profile selector or profile override. Review the Nexus configuration
templates and deployment-specific lane catalog before staging artifacts.

## 3. Prepare reviewed build inputs

Run:

```bash
python3 -I -S scripts/run_release_pipeline.py --help
scripts/build_release_bundle.sh --help
scripts/build_release_image.sh --help
```

The coordinator requires the following input groups for an ordinary Iroha 3
build:

- the full source commit, canonical epoch, release version, and a fresh output
  root
- an absolute, reviewed `git-cliff` executable and its SHA-256
- reviewed prebuilt binaries for every mandatory Linux/macOS/Windows bundle
  target, including the deploy-profile `koto` compiler from `kotodama_toolchain`
- an absolute, reviewed `zstd` executable and its SHA-256. For macOS builds
  that load `@loader_path/../lib/libzstd.1.dylib`, use the resolved executable
  path and supply the independently reviewed library digest with
  `--trusted-zstd-dylib-sha256`. The archive builder checks both files,
  copies them into a private prefix and rechecks both after compression.
- reviewed prebuilt Linux binaries for both `linux/amd64` and `linux/arm64`
  image platforms
- digest-pinned builder and runtime images
- exact reviewed Docker and Buildx executables, their SHA-256 values, the
  reviewed Buildx version string, and a bounded reviewed builder instance
- the required local evidence inputs, including a CBDC rollout directory
  unless the corresponding check is explicitly skipped

Skip flags are useful for bounded development runs. A summary that records a
skipped production gate is not promotion evidence.

The direct bundle and image builders are deterministic unsigned artifact
producers. Builders do not invoke signers, accept private-key material, or emit
per-artifact signature keys. The coordinator signs only the final closed
aggregate manifest.

## 4. Run the coordinator

Supply every reviewed input required by `--help`. This command outline shows
the identity, profile, signing, and publication controls; the target and tool
matrix arguments are intentionally represented by named placeholders so they
cannot be mistaken for reviewed values:

```bash
python3 -I -S scripts/run_release_pipeline.py \
  --version <X.Y.Z> \
  --source-commit <FULL_COMMIT> \
  --source-date-epoch <EPOCH> \
  --output-dir artifacts/releases \
  --git-cliff <ABSOLUTE_REVIEWED_GIT_CLIFF> \
  --trusted-git-cliff-sha256 <SHA256> \
  <REVIEWED_BUNDLE_AND_IMAGE_MATRIX_ARGUMENTS> \
  <REQUIRED_EVIDENCE_ARGUMENTS> \
  --external-signer <ABSOLUTE_AUTHENTICATED_EXTERNAL_SOFTWARE_SIGNER_ADAPTER> \
  --signing-public-key <RAW_ED25519_PUBLIC_KEY_FILE> \
  --trusted-signing-fingerprint <REVIEWED_SHA256> \
  --release-manifest-verifier <ABSOLUTE_REVIEWED_IROHA> \
  --trusted-release-manifest-verifier-sha256 <REVIEWED_SHA256> \
  --publish-target iroha3=<REVIEWED_TARGET_URI> \
  --publish-target shared=<REVIEWED_SHARED_TARGET_URI>
```

The signer adapter authenticates to its signing service at runtime. V1 fixes
`signing_provider=authenticated_external_signer`; verification establishes
authorized signatures over the exact release bytes, without backend-origin
claims. Software and optional hardware storage follow the same contract.
Never place private keys, PINs,
bearer tokens, or forwarded authentication headers in repository files,
command arguments, or release artifacts.

The output is created at `artifacts/releases/<X.Y.Z>/` unless another output
root is supplied. Review at least:

- `artifacts/` with each bundle, OCI archive, checksum sidecar, per-build
  manifest, `SHA256SUMS`, and per-target `release_bundle_inventory-*.json`
- `release_manifest.json`
- `release_manifest.json.sig`
- `release_manifest.json.pub`
- `publish_plan.json`, `publish_plan.sh`, and `publish_plan.txt` when targets
  were supplied
- `publish_plan_report.json` and `publish_plan_report.txt`
- `SUMMARY.txt`

## 5. Verify the closed artifact set

The pipeline runs `ci/release_bundle_inventory.sh` for every mandatory bundle
target. Both commands require Python 3.11+ and `zstd`. Pass an absolute path
with `--zstd` as the coordinator does, or use `zstd` on `PATH`. They execute
native binaries. Before checking downloaded bundles, verify the signed manifest
and artifact digests as described in
[`release_artifact_selection.md`](release_artifact_selection.md).
Use the original archive filename. For a direct or diagnostic bundle build,
run the following commands on a matching host.

```bash
ci/release_bundle_smoke.sh <iroha3-bundle>
ci/release_bundle_inventory.sh \
  --output <release_bundle_inventory.json> \
  --expect-version <X.Y.Z> \
  <iroha3-bundle>
```

The inventory checks the archive layout, Nexus configuration templates,
profile metadata, executable formats and CPU architecture. It records SHA-256
digests. Each deployment must supply its own signed genesis and expected hash.
Matching hosts run `iroha3d --version`, `iroha --help`, `kagami --help` and
`koto --version`. The bundled `koto test` then compiles and runs the
[two-caller probe](release_artifact_selection.md). Compare the recorded
`argument_probe_gas` values across matching native inventories.
Other hosts report `native_probes = not_run_foreign_target`. Use
`ci/release_bundle_smoke.sh` on a matching host for execution evidence.
The smoke command fails on a foreign target.
On Windows use native Python from the checkout with
`python -I -B -S ci/release_bundle.py smoke <iroha3-bundle>`.
Use `inventory` with the same inventory flags for a JSON report.

## 6. Authenticate the aggregate manifest

Production authentication uses one external Ed25519 signature over the final
canonical `release_manifest.json`:

- `release_manifest.json.sig` contains exactly 64 canonical raw Ed25519 bytes
- `release_manifest.json.pub` contains exactly 32 raw Ed25519 public-key bytes
- `--trusted-signing-fingerprint` comes from an authenticated review channel,
  not from the downloaded artifact set
- `--release-manifest-verifier` identifies the reviewed
  `iroha` executable
- `--trusted-release-manifest-verifier-sha256` independently pins that exact
  executable

Verify the tuple with `scripts/release_manifest_signing.py verify`; the native
contract invoked is `iroha app sorafs toolkit release-manifest`. Then verify every
candidate against both its checksum sidecar and the authenticated aggregate
manifest as described in `release_artifact_selection.md`.

The release pipeline accepts the signer contract through:

```text
--external-signer
--signing-public-key
--trusted-signing-fingerprint
--release-manifest-verifier
--trusted-release-manifest-verifier-sha256
```

There is no private-key or in-process signing fallback.

### Reconcile native compiler probes

For Kotodama G8, run the smoke and inventory commands in §5 on each matching
native host after verifying the downloads. Collect the five host inventories
under their original `release_bundle_inventory-<os>-<arch>.json` names in a
separate directory. Preserve the coordinator's inventories in `artifacts/`.
Use `manifest_sha256` from the successful pinned verification above.

```sh
python3 -I -B -S scripts/run_isolated_release_tool.py --stdin compare-native \
  --manifest "$RELEASE_ROOT/release_manifest.json" \
  --verified-manifest-sha256 "$VERIFIED_MANIFEST_SHA256" \
  --native-dir "$NATIVE_INVENTORIES" < ci/release_bundle.py
```

Retain the JSON result with the runner receipts. The comparison checks the
five bundle and coordinator inventory commitments, executable identities,
required commands, compiler ABI and matching gas for each private call.
A foreign-target inventory cannot supply native observations. Authenticate
each returned host inventory digest against the corresponding runner's
evidence separately. The comparison itself establishes neither physical host
identity nor signature validity.

## 7. Generate and replay the publication plan

When `--publish-target` is supplied, the coordinator generates the plan and
immediately reconstructs it from the manifest, artifact directory, target map,
signature tuple, fingerprint, and verifier pins. A production plan is valid
only when `publish_plan_report.json` has status `ok`.

For independent replay, call `scripts/publish_plan.py validate` with the plan
and the same independent inputs. The validation command requires
`--manifest-signature`, the public key, `--trusted-signing-fingerprint`,
`--release-manifest-verifier`, and
`--trusted-release-manifest-verifier-sha256`. Use `--previous-plan` to make a
target or layout change visible, and use the remote probe options only after
the candidate has actually been staged.

`--development-allow-unsigned-manifest` and the coordinator's corresponding
development-only option may be used for tests. They are never valid for
promotion.

The plan is an authenticated upload inventory, not an uploader. Publication
requires separately authorized infrastructure and must produce independent
registry, bucket, gateway, or package-repository receipts.

## 8. Close the release record

Keep the following evidence together for the exact candidate:

- full source commit, release version, and canonical epoch
- successful exact-SHA workspace release workflow run
- all target-specific bundle inventories and builder manifests
- aggregate manifest, signature, raw public key, authenticated fingerprint,
  and pinned verifier identity
- validated publication plan and report
- hosted SBOM and vulnerability scan
- OIDC/cosign provenance bundle and verification receipt, when produced by the
  authorized hosted release environment
- actual publication receipts
- rollback or yank rehearsal/record for the publication surface

The generic local pipeline does not create hosted SBOM, vulnerability,
OIDC/cosign, upload, promotion, or rollback evidence. Do not mark the release
published from `SUMMARY.txt` alone.

For an LTS designation, complete the additional selection and backport policy
in [`lts_selection.org`](lts_selection.org) after this procedure.
