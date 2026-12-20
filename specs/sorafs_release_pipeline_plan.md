---
title: SoraFS CLI/SDK Release & Testing Pipeline
summary: Current SF-6 release automation and QA surfaces.
---

# SoraFS CLI/SDK Release & Testing Pipeline

## Goals
- Automate build/test/release workflow for CLI and SDK packages.
- Ensure deterministic builds, signed artefacts, and changelog updates.
- Provide regression suites covering manifest build, CAR pack, proof streaming,
  and orchestrator integration.

## Pipeline Phases

1. **Lint & Format**
   - `cargo fmt`, `cargo clippy`, `eslint`, `go fmt` as applicable.
2. **Unit Tests**
   - CLI command tests (manifest parsing, proof request construction, signing,
     verification, and release guards).
   - SDK unit tests (API contracts).
3. **Integration Tests**
   - Run mock provider harness (SF-6c) + orchestrator tests.
   - Chunk-range smoketest.
   - Proof streaming checks.
4. **Packaging**
   - Build CLI binaries natively for Linux x86_64/aarch64 and macOS
     x86_64/aarch64; retain Windows x86_64 as the additional fifth target.
   - Rebuild each metadata-normalized platform archive twice, require
     byte-identical archive and manifest output, and run every packaged binary
     from a clean extraction.
   - Package SDK surfaces that are present in this repository, including
     JavaScript, JVM/Android, Swift, C#, Python, and Rust crate artifacts.
5. **Signing & Attestation**
   - Governed Ed25519 signature over the canonical aggregate release manifest
     from `signing_provider=authenticated_external_signer`, verified by the
     SHA256-pinned native validator. Signer implementation and key storage are
     operator choices; the signature establishes no software or hardware origin claim.
   - OIDC/cosign attestations for build provenance only.
   - SBOM/provenance generation for artifacts that have committed packaging hooks.
6. **Release Publishing**
   - Create Git tag, update changelog.
   - Publish committed package channels and governance release notes; add new
     package-channel workflows before advertising them.
   - Post release notes to governance channels.

## Testing Matrix

| Suite | Description | Trigger |
|-------|-------------|---------|
| `ci` | Lint + unit tests | PR |
| `integration` | Mock providers + orchestrator | nightly & release candidate |
| `self-cert` | Gateway conformance harness | release candidate |
| `smoketest` | Chunk-range CLI run | post-release |

## Tooling

- `ci/check_sorafs_cli_release.sh` checks source provenance and shipping features
  by default. Explicit `--diagnostics` runs formatting, Clippy, shell syntax,
  adversarial release-helper tests, and focused SoraFS crate tests; these
  diagnostics are not deployment prerequisites.
- `.github/workflows/sorafs-cli-release.yml` checks source integrity,
  validates `release/version-map.toml`, builds native Linux x86_64/aarch64,
  macOS x86_64/aarch64, and additional Windows x86_64 `sorafs_cli`,
  `sorafs_fetch`, and `iroha` candidates, packages
  `iroha` with its checked FFI header and deterministic manifest,
  generates an SPDX JSON dependency SBOM, fails on known high/critical
  vulnerabilities, rebuilds the whole platform archive for byte-identical
  replay, and executes all three binaries from each clean extraction. Linux
  and macOS also run the signer and its broker alias. For an exact
  `sorafs-cli-v<version>` tag or reviewed manual dispatch, it builds the
  canonical manifest for the exact five candidate trees twice and uploads the
  byte-identical unsigned manifest for an operator to sign outside GitHub with
  the independently administered external Ed25519 signer. The
  `sorafs-release-authentication` environment
  then admits a protected `sorafs-release-auth` runner only after the raw
  signature, raw public key, reviewed key fingerprint, native verifier path,
  and reviewed verifier SHA256 have been provisioned as public verification
  inputs. That job invokes `scripts/release_manifest_signing.py verify` and
  never receives a private key or invokes a signer. Release provenance and the
  promoted artifact remain dependency-blocked until candidate reconciliation
  and both native verification passes succeed. OIDC/cosign attestations are
  added afterward as provenance only; they do not authenticate the aggregate
  release manifest.
  `fixtures/documentation/sorafs_ci.md` remains an integration example, not the
  authoritative release workflow.
- `scripts/check_sorafs_release_automation.py` pins the three SoraFS workflows
  to reviewed full action commit hashes, rejects floating actions,
  `pull_request_target`, network-bootstrap shell commands, cancellable evidence
  jobs, missing release commands, and globally scoped OIDC permission. The
  fixture and SDK lanes pin Python 3.12, supported Go 1.26 where used, and Node 24 LTS runtimes, and the
  release gate installs only exact top-level versions from
  `scripts/requirements.txt` before its Python tests.
- SDK companion guard lanes are already wired through
  `.github/workflows/pr_sorafs_pin_register_sdk.yml` and
  `ci/check_sorafs_pin_register_sdk_guard.sh`, with Swift, JVM, C#,
  JavaScript, and Python checks delegated to the matching
  `ci/check_sorafs_pin_register_*_sdk.sh` scripts.
- Orchestrator SDK parity runs through `ci/sdk_sorafs_orchestrator.sh` so
  multi-source fetch, proof, and pin-registration client behavior stays tied
  to the release matrix.
  Its mobile job builds a fresh ABI-23 host bridge and the Kotlin fixture
  generator, runs the five canonical Kotlin/Java and Android managed/host-native
  tasks without cached execution, and verifies the bridge before and after use.
  `scripts/check_sorafs_mobile_parity_reports.py` requires bounded, link-free
  JUnit evidence with actual test cases and no failures, errors or skips for
  every task. An ABI manifest or another task's reports cannot replace missing
  execution. The uploaded summary contains only task IDs, counts and digests.
- Config templates for scripted runs live under `fixtures/documentation/`, but production
  release and gateway-self-cert helpers require explicit deployment inputs.
  They never substitute the committed `ci_sample` fixtures for a release
  manifest, signer, trusted fingerprint, or native verifier.
- Existing workflow steps call repository scripts directly; add reusable
  composite actions only when multiple committed release workflows share the
  same signing/publishing sequence.
- The repository `Jenkinsfile` remains the heavier integration/soak-test path;
  mirror the release-gate command order there when adding SoraFS stages.
- `scripts/release_sorafs_cli.sh` signs the canonical aggregate release manifest
  through the reviewed `authenticated_external_signer` adapter with exact
  `software` backend, then verifies the raw
  signature and governed raw public key through a SHA256-pinned
  `iroha app sorafs toolkit release-manifest` binary. The signer fingerprint, verifier
  path, and verifier digest are mandatory. The wrapper rejects missing,
  malformed, existing-output, symlinked, non-regular, or aliased inputs before
  producing public signature/key/verification artifacts.
  Every output directory ancestor remains descriptor-pinned across external
  execution. Publication and rollback use the retained directory/file
  descriptors; directory replacement, symlink substitution or changed output
  inodes abort the output set. Hosts without descriptor-relative no-follow
  publication fail before external execution instead of using a pathname
  fallback. The provider-independent software-signing contract is in place;
  production signer authorization and durable completed-operation integration
  remain tracked in [G02](sorafs/v1_implementation_goals.md). No HSM is required.
- `scripts/package_iroha_cli_release.sh` builds or packages
  `iroha` into `dist/iroha-release/`, stages the checked
  `include/sorafs_reference.h` C FFI header for downstream SDK bindings,
  records binary/header/archive SHA256 digests, records manifest and staged-file
  digests, and runs fixture smoke checks before archive creation. It is a
  deterministic unsigned artifact/checksum producer. Production signing is
  intentionally absent: the final package manifest and checksum sidecars enter
  the canonical aggregate `release_manifest.json`, and only that final
  evidence-complete inventory is signed by the independently administered
  external Ed25519 signer through
  `scripts/release_manifest_signing.py`.
  Packager options must provide explicit non-option-shaped values. Prebuilt
  binaries and the checked FFI header are rejected when they are symlinks,
  missing, non-regular, non-executable where required, or reached through
  symlinked parent components, and `--out-dir` is rejected when it is a symlink
  or parent-aliased before any cleanup can remove staged artifacts. Runtime
  keys are never staged or written into release artifacts. Archive creation
  uses a metadata-normalized tar/gzip writer
  (sorted entries, zero mtime, fixed uid/gid, deterministic file modes) so
  identical staged inputs reproduce the same archive hash. Generated `dist/*`
  artifacts remain untracked; keep only `dist/.gitkeep` committed.
- `scripts/package_sorafs_cli_candidate.py` assembles the whole platform
  candidate into a metadata-normalized tar/gzip archive with a canonical
  per-file digest manifest. It rejects symlinks, hardlinks, non-regular or
  mutable inputs, missing or unexpected changelog/license/runbook/reference-
  validator inventory, an embedded `version-map.toml` whose top-level release
  version differs from the candidate label, overlapping output paths,
  unsupported targets, and failed clean-consumer smoke runs. It stages the
  archive, manifest and checksums privately, installs the archive last and
  refuses existing output names. If publication fails, it rolls back files
  it can still identify as its own. The downstream
  aggregate-manifest builder repeats that exact embedded-map version binding
  before the candidate inventory can enter the externally signed manifest.
  The workflow invokes it twice per native
  target and compares the archive and manifest bytes before staging
  run-specific SBOM/SARIF evidence. This keeps volatile scanner metadata
  outside the deterministic archive while the final exact `SHA256SUMS`,
  provenance and the aggregate-manifest signature still bind both the archive
  and scan evidence.
- `scripts/sorafs_gateway_self_cert.sh` can be invoked post-deploy only with the
  complete aggregate release-authentication tuple: canonical manifest, raw
  Ed25519 signature/public key, reviewed signer fingerprint, and the reviewed
  native-verifier path plus its SHA256. The wrapper authenticates that tuple
  before it starts the gateway harness and records the verification receipt
  beside the self-cert evidence.
- `scripts/check_sorafs_production_readiness.py` is the final aggregate
  SoraFS promotion gate over the per-lane rollout/release evidence summaries.
  Final readiness also requires exactly one signed, payload-free
  `sorafs.production_readiness.foundational_prerequisites.v1` envelope covering
  the exact ordered set `SFM-1`, `SF-1`, `SF-2`, `SF-2c`, `SF-3`, `SF-4`,
  `SF-5b`, `SF-6`, and `SF-8a`. Each prerequisite row must be `verified`, carry
  a fresh non-zero SHA-256 evidence anchor that is unique across the envelope,
  carry its exact ordered `{gate, sha256}` rows in
  `readiness_summary_sha256`, and use the same final deployment ID and
  environment as every lane. The
  envelope is signed over domain-separated canonical JSON with Ed25519; the
  trusted public key is supplied at runtime, only its SHA-256 fingerprint is
  copied to the aggregate report, and private keys, raw evidence, signatures,
  and arbitrary payload fields are never copied there. The signing preimage is
  the ASCII domain
  `iroha:sorafs:production-readiness:foundational-prerequisites:v1` followed by
  a zero byte and the compact, key-sorted, ASCII-escaped JSON encoding of the
  whole envelope with only `signature.signature_hex` omitted; the algorithm and
  trusted-key fingerprint remain signed. Operators must also pin
  the exact monotonic release sequence and predecessor-envelope SHA-256 on the
  command line. This makes missing, duplicate, stale, future-dated, mixed-context,
  replayed, rolled-back, digest-tampered, self-signed, or signature-forged
  prerequisite statements fail closed instead of allowing later feature lanes
  to imply that their foundations were qualified.
  It requires each selected lane summary to be `ready`, have empty summary and
  artifact/load-error lists, carry fresh reviewed deployment-context
  fingerprints, cover that lane checker's full default required-kind set with
  no extra `required` rows, keep top-level evidence/artifact counts consistent
  with the validated rows, require evidence file counts to match the distinct
  recognized artifact paths, publish threshold metadata as a non-empty
  canonical non-negative integer map that the aggregate row preserves for
  release review, reject extra top-level lane-summary fields outside the
  schema-closed payload-free lane summary contract, validate allowed top-level
  lane metadata as payload-free canonical strings, non-negative integers,
  booleans, objects, and lists with expected container shapes, bind those
  metadata fields to the lane-specific contract that emits them, validate exact
  lowercase-hex binding-list metadata shapes before aggregate promotion, require
  every fingerprint-backed top-level scalar hex, string-list, positive-integer
  list, and tuple binding-list metadata field to declare its owning required
  artifact kind or kinds before aggregate fingerprint matching,
  validate exact lowercase-hex and positive-integer scalar list metadata shapes
  before aggregate promotion, validate governance public-head identifiers as
  lowercase hex list metadata before aggregate promotion, validate exact
  object-list metadata shapes before aggregate promotion, reject exact duplicate
  object-list metadata entries while preserving artifact order, reject
  domain-duplicate object-list metadata identities before aggregate promotion, require every
  object-list metadata field to declare its owning required artifact kind before
  its detail rows can be matched to recognized artifact fingerprints, validate exact
  object metadata shapes before aggregate
  promotion, require set-derived lane metadata lists to be duplicate-free and
  sorted in canonical order, sanitize malformed sensitive-field path diagnostics
  before writing aggregate errors,
  require required-row and artifact schema labels to match the owning checker
  evidence schemas, reject extra required-row fields outside the schema-closed
  payload-free required-row contract, require canonical unique artifact paths
  whose raw or repeatedly percent-decoded components do not contain traversal,
  hidden separators, drive prefixes, URI-scheme-like path tokens, or
  secret-looking labels, require
  lowercase SHA-256 digests, reject explicit artifact `status` labels
  outside successful states such as `passed` or `verified`, reject
  extra artifact-row fields
  outside the schema-closed payload-free
  artifact contract, require per-lane rollout/release checkers to normalize
  artifact row paths through the shared archive-label helper before summary
  rendering, deriving labels relative to evidence directories or safe explicit
  basenames, require top-level
  recognized-artifact inventory and validate it against the per-kind required-row
  artifact counts and `(kind, path, sha256)` identities plus matching required
  artifact metadata instead of ignoring it, validate schema-closed aggregate lane
  rows with canonical path, lowercase SHA-256, count, timestamp, list, and error
  shapes before release review, validate the schema-closed aggregate summary
  envelope before writing the final production-readiness report, require
  aggregate status to match canonical aggregate diagnostics, require ready
  aggregate summaries to carry complete deployment context for a final
  `prod`/`production` environment and only present, valid required rows whose
  deployment context matches the aggregate deployment block, require each
  aggregate required row deployment_id must match aggregate deployment_id, and
  require each aggregate required row environment must match aggregate
  environment,
  validate final
  aggregate required rows for exact present and missing row output contracts,
  validate invalid aggregate required-row metadata before blocked rows are
  emitted for release review,
  require aggregate recognized-summary counts to match present required rows,
  pin deterministic missing-row diagnostics for absent lane summaries, pin
  deterministic duplicate-summary diagnostics for duplicate lane summaries,
  count every duplicate lane-summary input while keeping one duplicate row
  diagnostic per gate, pin aggregate blockers for unknown schemas and explicit
  unrequired summaries, avoid payload or secret-bearing
  fields, reject unknown summary schemas discovered in summary directories,
  require an explicit final `--deployment-id`/`--environment` pair even for
  direct checker invocations, and share the same reviewed `deployment_id` with
  no non-reviewed or staging deployment markers plus a final
  `prod`/`production` `environment`
  before emitting
  `sorafs.production_readiness.aggregate_gate.v1`. The companion
  `scripts/run_sorafs_production_readiness.py` accepts reviewed per-lane
  summary paths, requires exactly one summary input per required gate plus one
  `--foundational-prerequisite-summary`, and requires the reviewed
  `--foundational-prerequisite-signer-public-key-hex`,
  `--foundational-prerequisite-signer-verifier`,
  `--foundational-prerequisite-signer-verifier-sha256`,
  `--foundational-prerequisite-release-sequence`, and
  `--foundational-prerequisite-previous-envelope-sha256` trust/continuity
  values. The verifier path and independently reviewed digest are runtime trust
  inputs used to replay the retained signer receipt; they do not add a replay
  evidence slot. The schema-closed foundational metadata row in its dry-run plan
  records only the prerequisite envelope path, exact required IDs, signer
  fingerprint, sequence, and predecessor digest; neither the aggregate row nor
  that metadata row stores signatures or evidence payload. Deterministic replay
  therefore remains the exact 22-input set: topology summary and signed
  envelope, resilience summary, signed lane inventory, foundational envelope,
  and 17 lane summaries. The runner also requires
  an explicit canonical `--deployment-id`/`--environment` pair whose deployment
  id passes the reviewed deployment-id policy, carries no staging markers, and
  whose environment is `prod` or `production`, advertises both flags as
  required final deployment context in `--help`, supports `@ARGFILE`, rejects
  explicit summaries for lanes
  outside a narrowed
  `--require-gate` selection, validates the schema-closed collection plan
  envelope against the built command plan and independently rechecks final
  production deployment context before dry-run output or execution,
  rejects reviewed summary, verifier, output, URL, and passthrough argument
  strings whose raw or repeatedly percent-decoded components contain
  secret-looking material, traversal, path separators, drive prefixes, or
  URI-scheme-like host/path tokens before they can enter dry-run plans,
  rejects non-object or non-strict-JSON collection-plan renderings before
  stdout or verifier launch,
  and emits that dry-run collection plan so release operators can inspect the
  full production-readiness command before invoking the aggregate gate.

### Foundational nine-to-17 hard cut

Each prerequisite evidence package must use plural `readiness_summaries`.
Every reference is opened and validated by its authoritative bundled lane
checker; a caller-supplied digest is not evidence. For packages covering more
than one lane, `evidence_generated_at_unix` is the maximum validated
`newest_generated_at_unix` of the referenced summaries. The builder copies the
validated ordered `{gate, sha256}` rows into the signed prerequisite row's
`readiness_summary_sha256`.

| Prerequisite | Exact ordered readiness gates |
|--------------|-------------------------------|
| `SFM-1` | `reputation` |
| `SF-1` | `reference_sdk_release` |
| `SF-2` | `pdp` |
| `SF-2c` | `por`, `potr` |
| `SF-3` | `gateway_compliance` |
| `SF-4` | `repair` |
| `SF-5b` | `gateway_load` |
| `SF-6` | `appeal_finance`, `governance_dag`, `hedging_billing`, `orderbook`, `reserve_rent` |
| `SF-8a` | `ai_prescreen`, `moderation_panel`, `pop_credentials`, `transparency` |

This mapping is an exact disjoint cover of the canonical 17 lanes. The builder
also opens the 17 independent `--lane-summary` inputs and cross-binds them to
the grouped prerequisite digests before producing the signer payload. The
aggregate checker independently validates the signed mapping, cross-binds the
grouped rows to the signed top-level `lane_summaries`, and rehashes the 17
summary files supplied to the promotion run. The singular
`readiness_summary` form, missing or reassigned lanes, reordered mappings,
digest-only packages, and compatibility fallback all fail closed.

Deterministic promotion and replay operate on 22 top-level inputs: the topology
summary and signed envelope, resilience qualification, the signed L1 lane
inventory, the foundational envelope, and 17 lane summaries. The nine package
files are transitively committed by the envelope and do not increase that
aggregate count. The repository has no
genuine production instance of this set today: test fixtures, dry runs,
configuration, and locally signed or fabricated summaries do not close the
external-evidence requirement.

## Versioning Policy

- **CLI binaries (`sorafs_cli`, `sorafs_fetch`, and release artifacts named
  `sorafs-cli`)** follow SemVer. Breaking CLI flags, output schemas, or Norito
  layouts require a major bump once the first public major is cut; additive
  commands and fixtures require a minor bump; fixes and docs-only release notes
  use patch bumps.
- **Rust SoraFS crates** (`sorafs_manifest`, `sorafs_car`, `sorafs_chunker`,
  `sorafs_orchestrator`, and `sorafs_node`) should stay aligned in release
  notes even when Cargo crate versions move independently inside the workspace.
- **SDK surfaces** currently covered by the pin-register guard are Swift,
  JVM/Android, C#, JavaScript (`javascript/iroha_js`), and Python
  (`python/iroha_python`). Version and publish them through their package-native
  tooling, but keep release notes tied to the same fixture and schema hashes as
  the CLI.
- `release/version-map.toml` is the schema-versioned cross-package release map.
  `scripts/check_sorafs_release_version_map.py` rejects extra fields, duplicate
  or unsorted package rows, ambiguous/symlinked paths, invalid SemVer, unsupported
  ecosystems, and versions that drift from Cargo, Gradle properties, npm,
  Python, MSBuild, or a canonical plain-SemVer source such as
  `IrohaSwift/VERSION`. The release workflow consumes the validated top-level
  release version and rejects a mismatched release tag before building artifacts.
  That top-level `release_version` must exactly equal the source-verified
  versions of the three shipping CLI binary packages `sorafs-orchestrator`,
  `sorafs-car`, and `sorafs-manifest`, so tags and archive labels cannot relabel
  different Cargo binaries.

## SBOM & Vulnerability Scanning

- The committed SoraFS CLI gate authenticates build lineage and the reviewed
  shipping feature graph before Cargo work. `ci/check_sorafs_cli_release.sh`
  covers formatting, Clippy, shell syntax checks,
  the `sorafs_reference.h`/`reference_ffi.rs` header-contract guard, and focused
  tests. The release workflow generates one source dependency SBOM at the gate
  and a separate Syft SPDX JSON SBOM from each Linux, macOS, and Windows binary
  package, including its deterministic canonical `iroha` CLI archive
  and FFI header, with Syft v1.44.0 and Grype v0.112.0 pinned explicitly. Both
  the source and platform SBOMs
  fail the candidate on high/critical Grype findings. Every platform package
  includes its platform-specific SBOM and SARIF report, the source scan, and
  all other candidate files in `SHA256SUMS`; requested provenance generation
  requires exactly the five expected target-triple checksum manifests, rejects
  duplicate entries or any listed/actual file-set mismatch, verifies every
  digest, and only then creates GitHub/Sigstore SLSA build
  provenance over the complete candidate set. The offline provenance bundle is
  retained with the candidate and verified together with the binaries. It does
  not replace the aggregate external Ed25519 signature or native
  verification receipt. Public promotion
  still requires a clean hosted run and the deployment/package canaries; source
  configuration alone is not release evidence.
- The five-target CLI archive implementation is present. Its hosted-run
  artifacts, authenticated external Ed25519 manifest signature and
  reviewed fingerprint,
  GitHub OIDC/Sigstore attestations, registry publication/withdrawal receipts,
  and deployed provider/gateway smoke records are external evidence. The
  reference SDK release lane remains a separate source gap: it does not yet
  build, publish, and clean-install all six JavaScript, Python, Kotlin/JVM,
  Java Android, Swift, and C# packages from one release-bound workflow. Boolean
  canary builders and source-tree parity tests do not substitute for those
  package-consumer records.
- Existing repository patterns to reuse include
  `scripts/js_sbom_provenance.sh` and
  `scripts/android_sbom_provenance.sh`. Keep generated SBOMs and the
  aggregate-manifest signature tuple beside the release hashes in the
  governance ticket.
- If release scanning needs central exceptions, add
  `security/vuln-exceptions.yaml` with expiry and approval fields in the same
  change that enforces the scanner. Do not reference exception files that are
  not committed.

## Changelog Automation

- Current SoraFS release evidence comes from `scripts/release_sorafs_cli.sh`,
  `scripts/package_iroha_cli_release.sh`,
  `scripts/package_sorafs_cli_candidate.py`, `status.md`, `roadmap.md`, and the
  governance release notes template. Keep the package archive, unsigned
  per-package manifest, all SHA256 sidecars, final aggregate-manifest signature
  tuple, and the completed rollback/yank record hash-addressed in the release
  ticket. The operational procedure for Cargo, npm, PyPI, NuGet, JVM/Android,
  Swift, and GitHub artifacts is
  `specs/sorafs/runbooks/release_rollback_yank.md`.
- Every deterministic CLI archive carries the checked root `CHANGELOG.md` and
  `LICENSE`. The version-specific release-notes template remains
  `fixtures/documentation/sorafs_release_notes.md`; operators must fill and review it,
  then attach its digest to the release ticket rather than letting automation
  invent governance-impacting prose.
- Add package-native changelog tooling in the same change as any new public SDK
  publishing workflow. Do not reference `.changeset`,
  `scripts/update_rust_changelog.sh`, or `scripts/update_go_changelog.sh` until
  those files are committed and wired into CI.
- Generated changelog updates should be reviewed with the release branch before
  publishing artifacts.
