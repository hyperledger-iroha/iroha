# CI Helpers

This directory hosts the developer-facing shell helpers that gate CI jobs
(`ci/check_*.sh`). Most scripts assume the default Cargo artifact layout under
`target/`, so keep that layout unchanged unless the entire toolchain is updated
as part of a coordinated migration.

## Affected Rust lanes

`ci/rust_lanes.toml` assigns every Cargo workspace package to exactly one
validation lane. `scripts/rust_ci.py` reads locked Cargo metadata, identifies
the package that owns each changed path, and expands that seed through the
workspace reverse-dependency graph. The PR workflow runs locked Clippy, build,
test, and documentation commands for the resulting package sets, then exposes
one required aggregate result.

The router fails closed to all lanes for unknown paths, deleted packages,
ambiguous mappings, and shared build inputs. Adding or removing a workspace
member therefore requires an explicit lane-manifest update. The release
workflow continues to run the complete workspace matrix on `main`, tags, and
manual release gates. Apply the `ci/full` label to a pull request to force all
seven routed Rust lanes before merge.

Use the same routing locally:

```sh
scripts/dev_workflow.sh
scripts/dev_workflow.sh --base origin/main
scripts/dev_workflow.sh --full
python3 scripts/rust_ci.py validate
```

## Authenticated external-lock Cargo corridor

Every Cargo-bearing step in `pr.yml` and `workspace_release.yml` enters through
`scripts/run_ci_cargo.sh`. Qualification is the first trust-bearing Python
operation, after bounded shell argument and runner-path normalization. The adapter
uses `scripts/prepare_authenticated_cargo_inputs.py` to download the immutable
numeric GitHub Actions artifact named by the reviewed record, without forwarding
the GitHub token to the signed redirect. It authenticates the artifact's sole
deterministic inner bundle, external Cargo v4 lock, and complete offline
`git/`/`registry/` cache by byte length, SHA-256, and a portable tree digest.
Each Cargo invocation copies that cache into private mutable state and forces
offline networking; the reviewed transport remains read-only input. The
normalized portable cache contains only non-executable immutable registry
archive/index and Git database inputs; expanded `registry/src` and
`git/checkouts` trees are rejected so Cargo reconstructs dependency sources in
invocation-private state.

The workflow and bootstrap scripts are themselves part of the candidate
checkout. GitHub's workflow-review/runner-approval policy is therefore the
trust boundary for pull requests: an unreviewed candidate must not be allowed
to run a modified workflow with the read-only `actions:read` token. Within an
approved run, that token is scoped only to the adapter step, used only for the
initial Actions API request, omitted from the signed redirect, and unset before
tool discovery or any Cargo child. The corridor does not claim to defend
against a reviewer approving a malicious replacement workflow or bootstrap
script.

On Linux and macOS the adapter delegates to
`scripts/run_authenticated_cargo.py`. On Windows it uses the portable
`scripts/run_authenticated_cargo_windows.py`, which has no Unix-only imports
and reconstructs the exact source tree and minimal read-only Git metadata from
the requested commit's objects. Both runners reject a workspace `Cargo.lock`,
require a completely clean source tree at the exact Git commit, bind the
reviewed Cargo-manifest-tree digest and Rust 1.93.1, install only the external
lock into a disposable read-only snapshot, seal the embedded Git revision, and
use an external target directory. Source, manifest, toolchain, qualification,
prepared cache, external lock, and snapshot identities are checked before and
after every Cargo command; multi-command affected-package lanes receive the
same checks around each individual command. Compile-unit profiling remains a
Unix/self-hosted lane.

The adapter's `--profile` form is deliberately narrower than the ordinary
corridor: the evidence label must be one of the four compile-unit lanes below,
and the Cargo vector must match that lane exactly. External-lock qualification
is still the first operation. After qualification, the adapter passes only the
reviewed lock, manifest, source, and Rust identities into
`profile_cargo_build.py`; that profiler owns the cold target, schema-v3 report
reservation, Cargo JSON stream, isolated tool/cache copies, and pre/post input
checks. The caller Cargo and Rustup roots must be canonical, owned, non-symlink
directories with mode `0700`.

### Four-validator authenticated release contract

The representative consensus closeout is not covered merely because the full
workspace test lane succeeds. Its exact release inventory is three
`nexus_and_streaming` autoscale/restart/drain tests and one
`native_amx_routing` rotating-validator test. Each run must use exactly four
validators, NPoS consensus, mandatory DA/RBC, `IROHA_TEST_REQUIRE_NETWORK=1`,
one test thread, release mode, and exact `4 passed / 0 failed / 0 skipped`
accounting. A sandbox-denied network is a failure, never a successful skip.

`scripts/check_authenticated_four_validator_contract.py` is the
execution-free source preflight for that requirement. It binds the exact test
names, four-validator builders, DA/RBC markers, legacy zero-skip transcript
contract, absence of a workspace `Cargo.lock`, and the fixed external-lock
suite boundary. While qualification is pending it writes a blocked report with
`cargo_started: false` and `network_started: false`, then exits nonzero before
the suite. With a valid reviewed qualification it reports source readiness;
that readiness is not itself runtime evidence.

The mutually exclusive runner mode is
`scripts/run_ci_cargo.sh four_validator_release_v1 --suite
four-validator-release-v1`. One authenticated exact-commit lifecycle builds
the `iroha3d`, `iroha`, and `kagami` release programs and exactly two
integration-test executables, then seals those five files in a held read-only
bundle. It invokes the test binaries directly for the ordinary and ignored
inventories and for each exact test, yielding twelve bounded harness commands.
The runner requires exactly one ordinary and zero ignored matches per case,
natural child completion, and a final `4 passed / 0 failed / 0 skipped`
transcript. Source, lock, reviewed cache, Rustup, tools, snapshot, target,
bundle, executable, and transcript identities are chained and rechecked; no
signal, kill, or timeout path is used inside the runner. The older
`run_nexus_cross_dataspace_atomic_swap.sh` launcher is not invoked. The
adapter is implemented and statically tested, but no runtime pass is claimed
until the pending external lock/cache qualification exists and the real
four-validator network run produces valid evidence.

`ci/authenticated_cargo_lock.json` is deliberately `pending`. Its null fields
are not a lock pin and must never be replaced with guessed or locally generated
values. Until an independent operator publishes and reviews the immutable
bundle, every Cargo lane fails before it resolves Cargo, rustc, or Git, creates
an output directory, makes a network request, or starts a workload child.
Qualification
changes the status to `qualified` and supplies the lock and bundle byte
lengths/SHA-256 values, complete cache-tree identity, manifest-tree SHA-256,
immutable positive-decimal Actions artifact ID, and reviewer identity. Use the
execution-free `scripts/qualify_authenticated_cargo_inputs.py` operator tool to
package an independently supplied Cargo v4 lock and normalized offline cache;
upload that deterministic inner bundle, then use the runtime-only Actions token
to download that exact positive-decimal artifact ID before publishing the
schema-closed reviewed record. The qualification pass does not accept a local
bundle, so a typo, expired ID, or unrelated upload cannot be recorded as
reviewed provenance. Never generate or update the lock as part of
qualification.

Actions artifact IDs are retention-bound and eventually expire. Retain the
exact deterministic inner bundle in independently controlled storage. Before
the Actions copy expires, re-upload those exact bytes and publish a newly
reviewed qualification containing the new immutable artifact ID. A new ID does
not revive or mutate an old qualification: it requires a new reviewed record
and, when that record is tracked control evidence, a new signed control commit.
This repository does not currently provide or claim a trusted long-term
upload/retention workflow.

Before the two artifact passes, derive the manifest digest with the same
descriptor-anchored implementation used by the Unix profiler. This command
invokes read-only Git inventory only, never Cargo: it requires a canonical
non-symlink repository root, an exact lowercase commit, a completely clean
tracked/index/worktree state, no non-ignored untracked files, and no workspace
`Cargo.lock`. It emits one compact canonical JSON object only after two stable
manifest reads agree. Retain that object with the review record and extract its
`manifest_tree.sha256` field; do not calculate or copy the digest from a dirty
candidate.

The complete operator sequence is:

```sh
python3 scripts/qualify_authenticated_cargo_inputs.py manifest \
  --root /absolute/clean/iroha \
  --source-commit "$SOURCE_COMMIT" \
  > /absolute/reviewed-manifest-tree.json

REVIEWED_MANIFEST_TREE_SHA256="$(
  python3 -c 'import json,sys; print(json.load(sys.stdin)["manifest_tree"]["sha256"])' \
    < /absolute/reviewed-manifest-tree.json
)"

python3 scripts/qualify_authenticated_cargo_inputs.py bundle \
  --cargo-lock /absolute/reviewed/Cargo.lock \
  --cargo-home /absolute/normalized-cargo-home \
  --out /absolute/iroha-authenticated-cargo-inputs-v1.zip

# Upload that exact file as the sole member of one Actions artifact, then use
# its returned positive-decimal ID. This token is runtime-only and is stripped
# before the signed object-store redirect is followed.
IROHA_CI_ARTIFACT_TOKEN="$ACTIONS_READ_TOKEN" \
python3 scripts/qualify_authenticated_cargo_inputs.py qualify \
  --repository hyperledger/iroha \
  --artifact-id "$ACTIONS_ARTIFACT_ID" \
  --manifest-tree-sha256 "$REVIEWED_MANIFEST_TREE_SHA256" \
  --reviewed-by "$INDEPENDENT_REVIEWER" \
  --out /absolute/authenticated_cargo_lock.candidate.json
```

The normalized Cargo home contains only immutable `git/db` and registry
archive/index inputs. Expanded `git/checkouts` or `registry/src` trees,
executables, links and special entries are rejected so Cargo reconstructs the
locked dependency sources itself in invocation-private state.

The ordinary target inventory and affected-package classifier read checked
manifests directly and therefore remain useful before qualification. The
workspace-excluded Sumeragi formal lane now has a separate execution-free
preflight. Its checked pending record binds the generated formal manifest,
independent harness lock, and repository tool-version/archive pins, while all
artifact, tool-payload, source-manifest and reviewer identities remain empty.
The preflight emits retained blocker evidence and returns before resolving
Java or starting Cargo, TLAPS/TLC, Apalache, Verus, or a network. It still
needs a private exact-source executor before a qualified state can be
supported. The data-only external-Q handoff preparer is present, but it does
not relax that executor requirement.
`scripts/qualify_authenticated_sumeragi_formal_inputs.py` supplies
the execution-free input side: `manifest` derives the shared complete clean
source identity, `bundle` deterministically packages the exact generated
manifest, reviewed harness lock, normalized Cargo cache, pinned Rustup tree and
five formal-tool payload roots, and `qualify` downloads the sole exactly named
bundle from a positive-decimal `hyperledger/iroha` Actions artifact before
exclusively writing a candidate record. The checked record remains pending and
the runner deliberately rejects that candidate until the executor is reviewed.

The formal operator sequence is:

```sh
python3 scripts/qualify_authenticated_sumeragi_formal_inputs.py manifest \
  --root /absolute/clean/iroha --source-commit "$SOURCE_COMMIT" \
  > /absolute/formal-source-identity.json
REVIEWED_SOURCE_SHA256="$(
  python3 -c 'import json,sys; print(json.load(sys.stdin)["workspace_source_manifest"]["sha256"])' \
    < /absolute/formal-source-identity.json
)"
python3 scripts/qualify_authenticated_sumeragi_formal_inputs.py bundle \
  --harness-lock /absolute/reviewed/formal/Cargo.lock \
  --cargo-home /absolute/normalized-cargo-home \
  --formal-tools /absolute/reviewed/formal-tools \
  --rustup-home /absolute/reviewed/rustup-home \
  --out /absolute/iroha-authenticated-sumeragi-formal-inputs-v1.zip
# Upload that exact ZIP as the sole Actions-artifact member first.
IROHA_CI_ARTIFACT_TOKEN="$ACTIONS_READ_TOKEN" \
python3 scripts/qualify_authenticated_sumeragi_formal_inputs.py qualify \
  --repository hyperledger/iroha --artifact-id "$FORMAL_ARTIFACT_ID" \
  --source-commit "$SOURCE_COMMIT" \
  --workspace-source-manifest-sha256 "$REVIEWED_SOURCE_SHA256" \
  --reviewed-by "$INDEPENDENT_REVIEWER" \
  --out /absolute/sumeragi_formal_qualification.candidate.json
```

The formal bundle basename is fixed to
`iroha-authenticated-sumeragi-formal-inputs-v1.zip`. Its stored ZIP contains
exactly the `cargo-home`, `formal-tools`, `formal-workspace`, and `rustup-home`
top-level roots. The formal-tool root has exactly `apalache`, `java`,
`tla2tools`, `tlapm`, and `verus`; those trees must expose the required Temurin
17, TLAPM commit/Linux asset, TLA2Tools 1.7.4, Apalache v0.52.2, and Verus
x86-linux layouts. Validation checks the Temurin release metadata, pinned
TLAPM/Apalache/Verus archive markers, and pinned TLA2Tools/Apalache leaf
hashes. Rustup contains only `settings.toml` and
`toolchains/1.93.1-x86_64-unknown-linux-gnu`. The inner bundle is capped at 16
GiB and 400,000 records, the outer artifact at another 64 MiB, each file at 4
GiB, the Cargo tree at 250,000 records, and the combined formal-tool/Rustup
payload at 150,000 records. The Cargo and payload trees together may not exceed
16 GiB.

Keep the formal candidate Q external to the source it measures. Q names the
complete source-manifest digest, so adding Q to that source would change the
digest and create a self-reference. Use a clean audited control checkout C for
the tracked pending template, handoff contract, preparation command, and helper
modules; use a separate clean measured source checkout S at Q's exact commit.
C and S must be canonical, disjoint exact-commit roots without a root
`Cargo.lock`. Transport Q into a third disjoint directory with a separately
reviewed positive signed-64-bit artifact ID, byte count, and SHA-256. That Q
artifact ID must differ from the formal input-bundle artifact ID.

Pre-create the output parent as a current-user-owned `0700` directory disjoint
from C, S, and Q's parent, then prepare the blocked receipt with CPython's
required isolated startup:

```sh
python3 -I -S scripts/prepare_authenticated_formal_fuzz_handoff.py \
  --corridor sumeragi-formal \
  --control-root "$AUDITED_CONTROL_C" \
  --control-commit "$CONTROL_COMMIT" \
  --source-root "$MEASURED_SOURCE_S" \
  --source-commit "$SOURCE_COMMIT" \
  --external-qualification /absolute/external/sumeragi-formal-qualified-Q.json \
  --qualification-artifact-id "$Q_ARTIFACT_ID" \
  --qualification-bytes "$Q_BYTES" \
  --qualification-sha256 "$Q_SHA256" \
  --out /absolute/private/formal-fuzz-handoffs/sumeragi-formal.json
```

Preparation reauthenticates C, S, the selected formal source blobs, pending
template, and held Q before exclusive publication. The receipt remains
`status: "blocked"` with `kernel_write_isolation_unavailable` and every
activity flag false. It cannot authorize formal execution; the checked record
stays `pending`, and the PR preflight still fails before tools or Cargo. The
separate `.github/workflows/nightly_sumeragi_formal.yml` workflow is diagnostic
and non-qualifying because it still installs and runs tools outside this
authenticated pending corridor. Do not treat its results as qualification or
wire Q into it; qualifying evidence stays in the pending corridor.

The nightly cargo-fuzz lane now has its own pending-only preflight and schema in
`ci/authenticated_fuzz_inputs.json`. The record fixes nightly-2025-05-08,
cargo-fuzz 0.13.2, the x86_64 Linux host, both excluded fuzz manifests and all
twelve targets. It reserves separate identities for both Cargo v4 locks, the
normalized offline Cargo cache, the complete Rustup nightly tree and embedded
Cargo/rustc/rustdoc binaries, the Rustup executable, cargo-fuzz executable,
source manifest, numeric artifact, reviewer, and bundle. Every unqualified
identity is honestly null. After exact HEAD/workflow-SHA and clean-tree checks,
`scripts/run_authenticated_fuzz.py` checks that exact pending record and emits
retained blocker evidence; it has no artifact transport or executor and rejects
all `qualified` records before artifact or tool discovery. The checked record
therefore stays pending even after an external qualification candidate exists.

`scripts/qualify_authenticated_fuzz_inputs.py` implements the two transport
passes without invoking Cargo, rustc, rustup, cargo-fuzz, or a workload. First,
run `manifest --root CLEAN_ROOT --source-commit 40_HEX_COMMIT` and retain its
complete clean-source document; qualification binds the exact
`workspace_source_manifest.sha256`. Then run `bundle` with
`--norito-cargo-lock`, `--ivm-cargo-lock`, `--cargo-home`,
`--rustup-toolchain`, `--rustup`, `--cargo-fuzz`, and the exclusive output
`--out .../iroha-authenticated-fuzz-inputs-v1.zip`. The deterministic stored
ZIP has exactly these roots: `locks/norito/Cargo.lock`,
`locks/ivm/Cargo.lock`, normalized `cargo-home/{git,registry}` trees,
`rustup-home/toolchains/nightly-2025-05-08-x86_64-unknown-linux-gnu`,
`tools/rustup`, and `tools/cargo-fuzz`. Links, special entries, expanded Cargo
sources, non-v4 locks, non-executable tools, and non-canonical paths or modes
are rejected. The bundle is limited to 8 GiB, the outer artifact to that plus
64 MiB, each file to 4 GiB, each lock to 16 MiB, each normalized tree to 64
GiB, the Cargo cache to 250,000 records, and the toolchain to 500,000 records.

Upload those exact ZIP bytes as the sole member of an immutable Actions
artifact; no trusted uploader is provided here. In an independent environment,
set the runtime-only `IROHA_CI_ARTIFACT_TOKEN` and run `qualify --repository
hyperledger/iroha --source-commit 40_HEX_COMMIT
--workspace-source-manifest-sha256 64_HEX_DIGEST --artifact-id POSITIVE_INTEGER
--reviewed-by REVIEWER --out NEW_CANDIDATE.json`. This pass accepts no local
bundle substitute: it downloads that numeric coordinate, requires the sole
member name above, reuses the bundle inspector's exact extraction and identity
semantics, and exclusively writes a schema-closed, self-validated candidate.
Retain the exact inner ZIP outside the finite Actions retention window; after
expiry, re-upload only those same bytes and independently qualify the new
artifact ID.

Keep the fuzz candidate Q external to its measured source S; copying Q into S
would change the complete source-manifest digest Q claims. Use the same
canonical disjoint custody model: audited clean control checkout C contains the
tracked pending template and preparation modules, while clean measured source
checkout S is at Q's exact commit. C and S must have no root `Cargo.lock`.
Transport Q through a third disjoint directory with its independently reviewed
positive signed-64-bit artifact ID, exact byte count, and SHA-256; its artifact
ID must differ from the fuzz input-bundle artifact ID. Pre-create a disjoint
current-user-owned `0700` output parent, then run:

```sh
python3 -I -S scripts/prepare_authenticated_formal_fuzz_handoff.py \
  --corridor nightly-fuzz \
  --control-root "$AUDITED_CONTROL_C" \
  --control-commit "$CONTROL_COMMIT" \
  --source-root "$MEASURED_SOURCE_S" \
  --source-commit "$SOURCE_COMMIT" \
  --external-qualification /absolute/external/nightly-fuzz-qualified-Q.json \
  --qualification-artifact-id "$Q_ARTIFACT_ID" \
  --qualification-bytes "$Q_BYTES" \
  --qualification-sha256 "$Q_SHA256" \
  --out /absolute/private/formal-fuzz-handoffs/nightly-fuzz.json
```

The command authenticates both roots, all selected fuzz source blobs, the
pending template, and held Q without downloading artifacts or starting tools.
Its receipt remains `status: "blocked"` with
`kernel_write_isolation_unavailable` and every activity flag false. Do not copy
Q into the checked record or wire Q, bundle downloads, or execution into the
release job. The checked record stays `pending` and its preflight still fails.
A separately reviewed isolated executor must implement the reserved clean
exact-source private snapshot, unchanged locks, private cache/Rustup/target
state, `CARGO_NET_OFFLINE=true`, no network or `cargo install`, fixed target
inventory and limits, and every extraction, source, tool, target-lease, and
per-target transcript checkpoint.

`scripts/run_authenticated_nexus_pr.py` is the shared execution-free pending
preflight for the Nexus cross-dataspace and cross-lane PR jobs. The schema-v2
record reserves a distinct offline input bundle and exact source/suite contract
for each job, including the corrected nonempty
`get_sumeragi_status_rejects_` cross-lane selector. It emits separate external
blocker evidence with every tool/Cargo/test/network/workload flag false and
rejects `qualified` before tool resolution. The execution-free
`scripts/qualify_authenticated_nexus_pr_inputs.py` can derive the shared source
identity, build each deterministic suite ZIP from a Cargo v4 lock, normalized
cache and complete Rust 1.93.1 Linux toolchain, then download both distinct
numeric `hyperledger/iroha` artifact coordinates and exclusively emit one
schema-closed external qualification Q. It does not provide or claim an
executor.

Build and upload both exact suite ZIPs independently, then qualify them
together:

```sh
python3 scripts/qualify_authenticated_nexus_pr_inputs.py manifest \
  --root /absolute/clean/iroha --source-commit "$SOURCE_COMMIT" \
  > /absolute/nexus-source-identity.json
REVIEWED_SOURCE_SHA256="$(
  python3 -c 'import json,sys; print(json.load(sys.stdin)["workspace_source_manifest"]["sha256"])' \
    < /absolute/nexus-source-identity.json
)"
python3 scripts/qualify_authenticated_nexus_pr_inputs.py bundle \
  --suite cross-dataspace --source-commit "$SOURCE_COMMIT" \
  --workspace-source-manifest-sha256 "$REVIEWED_SOURCE_SHA256" \
  --cargo-lock /absolute/reviewed/cross-dataspace/Cargo.lock \
  --cargo-home /absolute/reviewed/cross-dataspace/cargo-home \
  --toolchain-root /absolute/reviewed/1.93.1-x86_64-unknown-linux-gnu \
  --out /absolute/iroha-nexus-cross-dataspace-inputs-v1.zip
python3 scripts/qualify_authenticated_nexus_pr_inputs.py bundle \
  --suite cross-lane --source-commit "$SOURCE_COMMIT" \
  --workspace-source-manifest-sha256 "$REVIEWED_SOURCE_SHA256" \
  --cargo-lock /absolute/reviewed/cross-lane/Cargo.lock \
  --cargo-home /absolute/reviewed/cross-lane/cargo-home \
  --toolchain-root /absolute/reviewed/1.93.1-x86_64-unknown-linux-gnu \
  --out /absolute/iroha-nexus-cross-lane-inputs-v1.zip
IROHA_CI_ARTIFACT_TOKEN="$ACTIONS_READ_TOKEN" \
python3 scripts/qualify_authenticated_nexus_pr_inputs.py qualify \
  --repository hyperledger/iroha \
  --cross-dataspace-artifact-id "$DATASPACE_ARTIFACT_ID" \
  --cross-lane-artifact-id "$LANE_ARTIFACT_ID" \
  --source-commit "$SOURCE_COMMIT" \
  --workspace-source-manifest-sha256 "$REVIEWED_SOURCE_SHA256" \
  --reviewed-by "$INDEPENDENT_REVIEWER" \
  --out /absolute/nexus_pr_qualification.candidate.json
```

Keep Q external. Q names the exact source commit and complete source-manifest
digest, so adding Q to that measured source would change the digest it claims
and create a self-reference. Use a clean audited control checkout C for the
tracked pending template, handoff contract, preparation command and its helper
modules; use a separate clean measured source checkout S at the commit named by
Q. C and S must be canonical, disjoint exact-commit roots without a root
`Cargo.lock`. Transport the exact Q bytes into a third disjoint directory and
record their separately reviewed positive signed-64-bit artifact ID, byte count
and SHA-256; that ID must differ from both suite input-bundle artifact IDs. The
preparation command does not download Q.

Prepare one blocked, no-clobber receipt per suite from the audited command in C.
The destination must be a separate private (`0700`) directory outside C, S and
Q's parent:

```sh
python3 -I -S scripts/prepare_authenticated_nexus_pr_handoff.py \
  --suite cross-dataspace \
  --control-root "$AUDITED_CONTROL_C" \
  --control-commit "$CONTROL_COMMIT" \
  --source-root "$MEASURED_SOURCE_S" \
  --source-commit "$SOURCE_COMMIT" \
  --external-qualification /absolute/external/nexus-qualified-Q.json \
  --qualification-artifact-id "$Q_ARTIFACT_ID" \
  --qualification-bytes "$Q_BYTES" \
  --qualification-sha256 "$Q_SHA256" \
  --out /absolute/private/nexus-handoffs/cross-dataspace.json
```

Repeat with `--suite cross-lane` and a new output leaf. Preparation
requires CPython `-I -S` so no caller- or site-controlled startup code can run
before its bootstrap checks. It
reauthenticates all of C and S, the selected source inventory, the pending
template and held Q bytes before exclusive publication, then validates the
published receipt through retained descriptors. Its closed schema remains
`status: "blocked"` with
`kernel_write_isolation_unavailable`; every activity flag remains false. It is
a data-only handoff, not executor or
runtime evidence. The checked qualification stays `pending`, and the current PR
jobs continue to fail in their existing preflight. Do not wire Q or the suite
bundles into those jobs until a separately reviewed kernel-isolation boundary,
successor handoff schema and disposable exact-source executor exist.

Both Nexus bundle basenames are mandatory exactly as shown. Each stored ZIP
contains `nexus_input_bundle_manifest.v1.json`, `Cargo.lock`, and only the
`cargo-home` and `toolchain` top-level trees. The normalized Cargo tree has
only `git` and `registry` roots and no expanded `git/checkouts` or
`registry/src`; the complete toolchain is recorded under `toolchain` and must
provide executable `bin/cargo`, `bin/rustc`, and `bin/rustdoc` for the claimed
Rust 1.93.1 x86_64 Linux identity. Each inner bundle is capped at 16 GiB, its
outer artifact at another 64 MiB, each member at 4 GiB, each lock at 16 MiB,
the embedded manifest at 1 MiB, each input tree at 250,000 records and 64 GiB,
and the central directory at 128 MiB; the 16 GiB bundle cap remains the tighter
combined payload bound.

Neither lane silently falls back to the workspace lock. The checked record
stays pending, and a prepared blocked handoff cannot authorize execution.
Retain both inner ZIPs and Q outside Actions retention and re-review every
replacement artifact coordinate.

## Execution-disabled Linux isolation contracts

`scripts/linux_isolation_contract.py` and
`ci/linux_isolation_qualification.json` reserve the closed v1 provision,
request, entry, terminal, and pending-record shapes only. They provide no
isolation authority, C helper, rootfs, or workflow integration; the checked
record is pending and the contract cannot authorize execution.

`scripts/authenticated_exact_source_worker.py` and
`scripts/authenticated_sumeragi_formal_plan.py` are a fake worker and fixed
plan for library and mutation tests only. They expose no CLI or process
launcher, create no realm, and are not called by the current v1 handoffs,
which remain data-only and never execute. Nothing imports or downloads these
contracts from a workflow. Production remains blocked until a prebuilt,
independently reviewed Linux helper and rootfs exist and an atomic durable
successor authority is implemented and reviewed.

## Compile-unit ratchet

`scripts/check_compile_unit_budget.py` is an execution-free evaluator: it never
invokes Cargo, rustc, or Cargo metadata. During qualification, each actual build
lane must produce a schema-v3 report and adjacent Cargo JSONL stream with
`scripts/profile_cargo_build.py`. The PR gate captures them for Rust-affecting
changes, and the workspace release gate captures them before any downstream
build, test, documentation, coverage, Clippy, or adversarial job can pass. All
four captures run sequentially in one job with fresh targets and one job count,
so they share a comparable host, toolchain, path, and environment identity. The
guard authenticates each stream, rebuilds the unique compiler-artifact
inventory, and requires zero growth for exactly these commands:

- `cargo build --locked -p iroha_data_model --lib`
- `cargo build --locked -p irohad --bin iroha3d`
- `cargo build --locked -p iroha_cli --bin iroha`
- `cargo build --locked --workspace --release`

Pass one cold `--profile-report` for every lane. All four reports must identify
the same source revision, manifest tree, authenticated external lock, host,
Rust 1.93.1 toolchain, job count, and selected environment. This reuses Cargo
JSON from the real build instead of compiling a second graph only to measure
it. Schema-v3 unit identity includes package, target kind/crate types, sorted
features, and the complete Cargo profile; duplicate artifact messages count
once, and any compiled occurrence takes precedence over a fresh occurrence.

`ci/compile_unit_baselines.json` intentionally records all four baselines as
`pending`: independently reviewed profiles for the exact baseline revision and
authenticated lock are not available. The contract therefore fails closed; it
does not substitute guessed counts. Qualification must pin the baseline source,
manifest and lock identities, comparable host/toolchain/environment identity,
each report and message-log hash, exact byte length, inventory hash, and unit
count. Never mark the entries `qualified` or raise a count merely to accept an
unexplained regression.

Qualification is a two-pass, execution-free review. First build the canonical
bundle from exactly four valid reports and their adjacent JSONL/stderr files,
then upload that ZIP as the sole member of one Actions artifact:

```sh
python3 scripts/qualify_compile_unit_baseline.py bundle \
  --profile-report /review/iroha_data_model_lib.json \
  --profile-report /review/irohad_iroha3d.json \
  --profile-report /review/iroha_cli_iroha.json \
  --profile-report /review/workspace_release.json \
  --out /review/iroha-compile-unit-baseline-profiles-v1.zip
```

After GitHub assigns the artifact's positive-decimal ID, publish a candidate
baseline only by downloading and authenticating that exact artifact coordinate:

```sh
IROHA_CI_ARTIFACT_TOKEN=/runtime/secret \
GITHUB_REPOSITORY=hyperledger/iroha \
python3 scripts/qualify_compile_unit_baseline.py qualify \
  --baseline-revision <40-lowercase-hex> \
  --artifact-id <existing-actions-artifact-id> \
  --reviewed-by <independent-reviewer> \
  --out /review/compile_unit_baselines.candidate.json
```

The token is sent only to the Actions API request and never to its signed
redirect. Qualification refuses a local `--bundle`: this prevents pairing
unrelated bytes with a nonexistent or unrelated artifact ID. Review and copy
the candidate into `ci/compile_unit_baselines.json`; neither pass replaces an
existing output.

Compile-profile Actions artifacts are retention-bound. Retain the exact
canonical baseline ZIP bytes in independent review storage and complete
qualification while the referenced artifact still exists. Before expiry (or
after expiry when the independently retained bytes are still available),
re-upload those exact bytes as the sole artifact member, authenticate the new
positive-decimal ID with `qualify`, and publish a newly reviewed baseline
record in a new signed control commit. Do not rebuild or re-bundle reports to
renew an ID: changed ZIP bytes are new evidence and require a fresh review.

While the external-lock qualification is pending, profiler dispatch stops
before Cargo and produces no claimed report. Once the lock is qualified, both
workflows upload the schema-v3 reports, adjacent JSONL/stderr logs, timing
output, and the evaluator report under `always()`. The evaluator still exits
non-zero while the checked baseline is pending, so these artifacts can be
reviewed to qualify a baseline without letting either gate go green. The PR
`rust_required` aggregate includes this result, and every downstream release
job depends on it.

Authenticated Cargo evidence uploads use `if: always()` for diagnostics and
`if-no-files-found: error`; a successful workload cannot pass merely because
its evidence reservation or report is absent. PR prebuilt binaries are likewise
closed by `scripts/check_prebuilt_binary_artifact.py`: the uploaded four-file
payload carries a canonical manifest binding every byte to `GITHUB_SHA` and the
exact reviewed lock/cache qualification, and each consumer verifies that
manifest before making or executing the files.

## Focused dependency-graph ratchet

`python3 scripts/check_dependency_budget.py` enforces the exact no-growth
limits in `ci/dependency_budget.json`. The checked-in scopes cover source
graphs rooted at the shipping crates `iroha_data_model`, `irohad`, and
`iroha_cli`, plus a whole-workspace/all-targets scope whose roots include
development dependencies. CI runs this source-only check before classifying
affected Rust lanes, so it does not fetch crates, invoke Cargo, depend on the
host target, or rewrite `Cargo.lock`.

The ratchet resolves workspace inheritance, local path dependencies, and root
path patches directly from the Cargo manifests. “Required” metrics count
non-optional dependency declarations; “declared” metrics include optional
declarations too. Both include normal, build, and target-specific declarations
as a cross-platform upper bound. Development dependencies are included only
for configured roots, matching Cargo's rule that dependency crates do not
contribute their own dev graph. The limits cover local/workspace/path package
counts, unique external package names, and manifest dependency edges. They are
deliberately described as a reproducible source graph: use the compile-unit
guard or an actual Cargo profile when compiler-unit or fully resolved
registry-package evidence is needed.

After an intentional dependency reduction, refresh the exact limits with:

```sh
python3 scripts/check_dependency_budget.py \
  --config ci/dependency_budget.json \
  --write-baseline
```

Review the resulting diff and the content-derived manifest fingerprint. Never
raise a limit merely to accept unexplained growth; reductions pass the existing
ceiling and should ratchet it downward in the same change. Required UI/media
stacks listed in `denied_required_packages` cannot be blessed by a refresh.
Any manifest-fingerprint drift fails closed until that dependency change and
the refreshed exact limits are reviewed together.

For diagnostic comparison with a Cargo-resolved graph, opt in explicitly. The
command remains locked unless `--allow-lock-update` is provided:

```sh
python3 scripts/check_dependency_budget.py \
  --resolved -p iroha_data_model \
  --max-total-packages <reviewed-limit>
```

## Repository structure ratchets

Fast, read-only checks keep structural and provisioning debt from returning:

- `python3 scripts/check_source_file_budget.py` caps production and test source
  files across the complete non-ignored candidate tree, including files not
  yet staged, and applies an exact no-growth ratchet to legacy files that are
  still above the limit. Intentional splits should lower
  `ci/source_file_budget.json`; unexplained growth must not refresh it. The
  checked-in `aggregate_rust` section pins the reviewed first-party Rust
  baseline, the 4,540,000-line `closeout_ceiling`, and a lower non-blocking
  working target. Closeout has converged `ratchet_ceiling` to the same
  4,540,000-line value. Both ordinary PR checks and the exact-SHA release gate
  therefore run `--require-objective`; JSON reports expose top-level
  `rust_lines`, `objective_met`, and `findings` fields. The ratchet may only
  move downward. `--write-baseline` preserves the reviewed provenance and
  targets and refuses to raise it.

The aggregate baseline is the task-start tree at
`cd05eebfc07c9742734b9d684394c4fe89cdb7c5`: 5,067,263 logical Rust lines.
The checker counts tracked and non-ignored untracked regular `*.rs` files with
UTF-8 `splitlines()`, excluding only the checked-in `excluded_prefixes`. The
closeout ceiling is 4,540,000 lines, 20,536 lines below the bare ten-percent
ceiling of 4,560,536. The reviewed closeout candidate is 4,520,027 lines, a
547,236-line reduction from baseline with 19,973 lines of mandatory-ceiling
headroom. The 4,500,000 working target remains a non-blocking stretch goal.
These values are provenance and ratchet evidence, not permission to regenerate
the immutable baseline from a later candidate.
- `python3 scripts/check_compile_time_table_assets.py` verifies the exact size
  and SHA-256 of the versioned binary tables decoded into Rust constants,
  reconstructs every removed declaration from its pinned Git preimage, rejects
  stray binary files, and requires exactly one fixed-size `include_bytes!`
  consumer per asset.
- `python3 scripts/check_cargo_feature_hygiene.py` rejects workspace-wide
  feature injection and implicit default-feature ownership across every
  workspace member. Capability bundles belong to the crate or binary that
  consumes them.
- `python3 scripts/check_workspace_target_inventory.py` keeps ordinary
  workspace builds limited to the first-release shipping executables. It
  resolves package-local default features, workspace dependency feature
  unification, and explicit/automatic binary targets directly from the checked
  manifests; it never invokes Cargo or consumes an unauthenticated lock.
  Fixture generators, probes, benchmarks, and evidence tools require explicit
  opt-in.
- `python3 scripts/check_ivm_kotodama_state_map_assets.py` authenticates the
  exact package-local Kotodama sources used by the durable state-map runtime
  suite. It pins every preimage's byte length, SHA-256, order, owning external
  test name, and sole `include_str!` consumer while preserving all 25 wrappers.
- `python3 scripts/check_ivm_kotodama_integration_assets.py` authenticates the
  72 package-local Kotodama integration sources and their exact live-current
  raw-literal preimages, ordered ownership and sole consumers. Its typed case
  registries map all 142 opening logical tests while retaining the two names
  invoked outside the test family and every other required external wrapper.
- `python3 scripts/check_kotodama_test_sources.py` keeps the original 248
  compiler/semantic/IR fixture assets, 60 historical retained-template rows,
  and their migration manifest byte-exact. Live ownership is deliberately
  separated: `scripts/check_kotodama_source_registries.py` authenticates the
  current compiler, semantic, and IR typed registries, all package-local
  assets and sole consumers, external wrappers, and the 53 retained multiline
  templates that remain after registry consolidation.
- `python3 scripts/check_cli_soracloud_asset_migration.py` authenticates the
  17 package-local templates consumed by the CLI SoraCloud source, every Rust
  include target, the 232 ordered test names and attributes, per-test assertion
  inventory, and the audited 30,293-to-26,556 Rust-line accounting. The three
  deliberately retained current helpers remain source implementations rather
  than stale donor assets.
- `python3 scripts/check_iroha_client_test_registry.py` pins all 402
  current-aware client logical cases, their exact 381-test target mapping,
  operational selectors, ordered attributes, bodies, and assertions, and the
  audited 36,563-to-29,574 six-file Rust-line accounting. Production client
  code and current-only test companions remain unchanged.
- `python3 scripts/check_connect_bridge_logical_registry.py` authenticates the
  246-case Connect bridge closure, keeps four operational or source-inspected
  wrappers literal, maps the other 242 cases to stable IDs, and pins exact
  attributes, bodies, assertion order, the sole inventory consumer, and the
  audited 36,878-to-26,887 Rust-line accounting.
- `python3 scripts/check_core_sorafs_logical_registry.py` authenticates all 184
  Core SoraFS logical cases, keeps 21 operational or documentation-bound
  wrappers literal, maps the remaining 163 cases to stable IDs, and pins exact
  attributes, bodies, assertions, the sole inventory consumer, and the audited
  16,903-to-9,995 four-file Rust-line accounting.
- `python3 scripts/check_bfv_test_registry.py` authenticates the 287-row BFV
  release-audit fixture and all 245 source-bound BFV tests, including their six
  `bfv-accel` gates, exact bodies, 684 ordered assertions, inventory consumers,
  and the audited 22,369-to-5,192 in-place Rust-line accounting.
- `python3 scripts/check_core_query_logical_registry.py` authenticates all 105
  Core query cases, preserves eight documented selectors as literal wrappers,
  binds the other 97 cases to stable IDs, and pins async/sync signatures, exact
  bodies, 374 ordered assertions, and the audited 11,440-to-5,677 three-file
  Rust-line accounting.
- `python3 scripts/check_iroha_config_user_logical_registry.py` authenticates
  all 352 user-configuration cases, preserves 19 operational selectors as
  literal wrappers, binds the other 333 cases to stable IDs, and pins 1,017
  ordered assertions, all 21 package-local configuration fixtures, and the
  audited 38,912-to-31,741 eleven-file Rust-line accounting.
- `python3 scripts/check_cli_sorafs_logical_registry.py` authenticates all 227
  CLI SoraFS cases, preserves 18 operational selectors as literal wrappers,
  binds the other 209 cases to stable IDs, and pins exact attributes, bodies,
  907 ordered assertions, the sole inventory consumer, and the audited
  25,608-to-20,096 in-place Rust-line accounting.
- `python3 scripts/check_block_logical_registry.py` authenticates all 309 Core
  block cases and 1,343 ordered outcomes, preserves five operational wrappers,
  replays 1,794 exact test/support fragments, and pins the byte-identical
  239-function production manifest plus audited 36,816-to-27,285 seven-file
  Rust-line accounting.
- `python3 scripts/check_torii_soracloud_logical_registry.py` authenticates all
  92 Torii SoraCloud cases, preserves nine operational wrappers, binds the
  other 83 cases to stable IDs, and pins seven async signatures, exact bodies,
  254 ordered assertions, the sole inventory consumer, and the audited
  17,963-to-14,029 two-file Rust-line accounting.
- `python3 scripts/check_torii_sorafs_api_logical_registry.py` authenticates all
  308 typed Torii SoraFS API cases, their 146 synchronous and 162 asynchronous
  signatures, exact bodies, and 1,508 ordered assertions. It pins the sole
  inventory consumer and the audited 55,152-to-38,272 in-place Rust-line
  accounting, including authenticated-operator storage-token admission and
  operator-scoped quota coverage.
- `python3 scripts/check_sorafs_orchestrator_cli_logical_registry.py`
  authenticates all 101 SoraFS orchestrator CLI cases, preserves three
  documented wrappers, binds the other 98 cases to stable IDs, and pins exact
  bodies, 413 ordered assertions, companion bindings, and the audited
  24,980-to-21,388 three-file Rust-line accounting.
- `python3 scripts/check_irohad_main_logical_registry.py` authenticates all 230
  daemon-main logical cases, preserves 25 operational wrappers, binds the
  other 205 cases to stable IDs, and pins sync/async/result signatures, 730
  ordered assertions, unchanged direct companions, and the audited
  22,321-to-17,267 six-file Rust-line accounting.
- `python3 scripts/check_core_domain_logical_registry.py` authenticates all 154
  Core domain cases, preserves six documented wrappers, binds the other 148
  cases to stable IDs, and pins 419 ordered assertions, unchanged production
  residual and universal-account/alias semantics, and the audited
  11,543-to-5,329 three-file Rust-line accounting.
- `python3 scripts/check_sorafs_reputation_runtime_logical_registry.py`
  authenticates all 70 SoraFS reputation-runtime cases, preserves the one
  source-inspected publication-construction wrapper, binds the other 69 cases
  to stable IDs, and pins 767 ordered outcomes, exact recursive companions,
  byte-equivalent case bodies, and the audited 13,887-to-10,222 Rust-line
  accounting.
- `python3 scripts/check_kura_logical_registry.py` authenticates the complete
  87-source Kura closure and all 868 logical cases. It preserves 223 exact
  operational libtest selector identifiers, keeps the five truly
  source-inspected or cross-case wrappers byte-literal, binds 640 internal
  cases to stable IDs, and pins 4,292 assertions, all recursive edges,
  production/non-case replay, and the audited 155,276-to-105,793 Rust-line
  accounting.
- `python3 scripts/check_sumeragi_localnet_logical_registry.py` authenticates
  all 74 multi-peer localnet cases, preserves six operational/source-inspected
  wrappers, binds the other 68 cases to stable IDs, and pins 340 outcomes,
  sync/async/result signatures, exact DA/RBC/network markers, unchanged direct
  companions, and the audited 10,695-to-6,765 three-file Rust-line accounting.
- `python3 scripts/check_core_soracloud_logical_registry.py` authenticates all
  261 live-current Core SoraCloud logical cases. It keeps 125
  whole-repository selectors as literal wrappers, maps the remaining 136 cases
  bijectively to stable typed IDs, pins the versioned inventory and sole
  consumer, and records audited 44,235-to-36,118 Rust-line accounting while
  leaving the production prefix byte-identical.
- `python3 scripts/check_torii_routing_logical_registry.py` composes the
  original 529-case routing inventory with its live-current v2 mapping. It
  retains 37 documented selectors as literal wrappers, maps 462 internal
  targets to stable typed IDs, authenticates the five-file residual source and
  sole inventory consumer, and records audited 73,028-to-58,199 Rust-line
  accounting without Rust splitting.
- `python3 scripts/check_sumeragi_v2_logical_registries.py` authenticates the
  21-file worker/runtime/effects test closure. It retains 321 exact release,
  CI, formal, and source-contract selectors, maps the other 297 cases to
  stable family IDs, pins all three package-local inventories and source
  results, and records audited 119,961-to-99,402 Rust-line accounting while
  preserving every non-case source byte.
- `python3 scripts/check_xtask_sorafs_consolidation.py` authenticates the
  exact 473-byte Taikai fixture preimage and sole consumer, all 88 ordered
  SoraFS xtask test names and attributes, the helper-definition inventory, and
  audited 10,896-to-9,157 Rust-line accounting. Current-only merge regions are
  retained.
- `python3 scripts/check_current_aware_helper_tranche.py` pins the closing
  source hash and line count for every file in the 22-owner current-aware
  helper tranche. It authenticates ordered test names and attributes for 20
  owners, plus the exact SoraFS-node and Iroha-JS-host logical-case catalogs
  and their sole aggregate-digest consumers, without weakening coverage after
  typed-ID migration. The six package-local assets and 163,791-to-141,710
  Rust-line accounting are exact; missing, duplicated, or drifted owners fail.
- `python3 scripts/check_note_stark_constraint_consolidation.py` expands the
  shared proof-managed-note constraint macro for both IVM private notes and
  PQ-MASP, then compares each expansion with its exact current opening body.
  It pins the profile-specific distinct-value scratch offsets, all 30 ordered
  test names and attributes, the public declaration inventories, and audited
  8,182-to-7,212 Rust-line accounting.
- `python3 scripts/check_zk_current_aware_consolidation.py` authenticates the
  80-function core ZK body migration against the exact current opening and
  donor-base preimages. It pins all 115 ordered test names and attributes, all
  opening functions and public declarations, the 51 changed logical-test IDs,
  current verifying-key size-boundary coverage, and audited
  16,107-to-14,710 Rust-line accounting without Rust splitting.
- `python3 scripts/check_exact_assertion_rows.py` expands private typed
  assertion-row macros across 64 current-aware test owners and compares every
  ordered `assert!`, `assert_eq!`, and `assert_ne!` argument stream with the
  immutable `1db922ca` opening. The checked inventory pins each source
  preimage/result and audited gross/replacement accounting for a 51,130-line
  reduction without changing logical test wrappers or production behavior.
  Core domain, CLI SoraFS, daemon main, and SoraFS reputation runtime graduated
  from this overlapping evidence set to their stronger source-bound logical
  registry guards; they are deliberately counted only by those guards.
- `python3 scripts/check_sumeragi_v2_core_test_consolidation.py` pins all 92
  ordered v2-core reducer tests and attributes, every opening function, the 29
  concrete WAL/event/certificate helpers and their consumers, and the exact
  current-only committee-fallback companion. It records audited
  7,896-to-6,659 Rust-line accounting while requiring the NetworkId,
  equal-vote quorum, and durable-timeout cases introduced after the donor base.
- `python3 scripts/check_runtime_provider_broker_alias_consolidation.py`
  preserves the broker's immutable `1db` opening and expands its 92 audited
  path/type aliases and 56 provider-slot constants back to that exact token
  stream. The composite guard also authenticates the 14-file source-bound
  registry of 163 stable IDs plus six byte-literal operational wrappers, all
  969 assertions, and the residual production tokens. It records the logical
  family's 54,822-to-42,783 reduction (12,039 lines) and the cumulative
  56,867-to-42,783 reduction (14,084 lines), including the previously accepted
  2,045-line main-file alias consolidation.
- `python3 scripts/check_izanami_chaos_consolidation.py` pins all 154 ordered
  chaos-harness test names and attributes, their 467 assertion macros, every
  opening function and public declaration, and the current SoraFS owner,
  rate-limit bypass, universal-account, and four-validator topology markers.
  Its shared endpoint, network, configuration, and progress-result helpers
  record audited 13,015-to-12,319 Rust-line accounting without Rust splitting.
- `python3 scripts/check_data_model_soracloud_proof_catalog.py` authenticates
  the package-local SoraCloud proof-schema expectation catalog, its exact byte
  length and hash, sole Rust consumer, five ordered current logical cases and
  binding inventory, feature-gated assertion traces, and all 14 original named
  wrappers. The retired material-proof surface is not reintroduced. It
  also reconstructs five externalized manifest JSON preimages exactly and pins
  all 216 named tests and attributes across the shared assertion-helper family.
- `python3 scripts/check_generated_artifacts.py` validates
  `generated-files.toml`, requires reproducible ownership for checked-in
  generated source, and rejects tracked build, cache, package, and `dist`
  outputs.
- `python3 scripts/check_nexus_provisioning_templates.py` rejects runtime
  signing keys in production/default Nexus and Taira templates, requires
  dedicated `/run/secrets/iroha` file handles, and checks paired client/server
  exact-network identities.

Their focused regression tests live under `scripts/tests/` and
`pytests/scripts/`; the PR classifier runs them before selecting Rust lanes.

## Reproducible Cargo profiling

Use `scripts/profile_cargo_build.py` to capture compiler work without changing
the repository-local `target/` layout used by CI. The profiler requires its
target, report, caller-private Cargo home, and caller-private Rustup home to be
external and disjoint. It takes bounded, inode-independent copies of the exact
clean Git-selected source bytes, Cargo `registry/` and `git/` cache roots, and full
Rustup tree. Cargo runs only from the read-only source snapshot, against the
writable private cache/toolchain copies and private HOME/tmp. It adds
`--locked`, Cargo JSON messages, timing output, and a deterministic job count,
then records the source, authenticated external lock, initial
cache/toolchain/warm-target,
environment, PATH/core-tool, and compiled-unit fingerprints alongside
wall-clock and completed-child resource measurements. Cargo, rustc, and Git
are privately copied and byte-bound; other helpers reachable through the
recorded PATH are not copied or byte-authenticated.

After Cargo exits, the profiler re-captures the caller source/HEAD,
manifest tree, external lock identity, caller cache/toolchain, original and
private core tools, and the private execution source. The repository
`Cargo.lock` must be absent: Cargo receives only the separately reviewed lock,
whose SHA-256 and byte length are verified before and after execution. Git
reads have optional locks, fsmonitor,
untracked-cache, hooks, and ambient system/global configuration disabled. Only
top-level `valid: true` reports are comparable; any drift invalidates the
report and makes an otherwise successful profile exit with status 3.

Do not invoke the raw profiler using a partial command copied from this
document. The former abbreviated example omitted required cache-bundle,
cache-tree, and qualification byte/hash claims and was not a runnable
authenticated command. Enter through the audited runner, which reads those
claims from the checked qualification. This complete cold historical
source/control form is available only after both the qualification and its
artifact are independently reviewed:

```sh
cd /absolute/clean/audited-control-checkout
IROHA_CI_CARGO_HOME=/absolute/prepared/baseline/cargo-home \
RUSTUP_HOME=/absolute/private/rustup \
python3 scripts/run_authenticated_cargo.py \
  --root /absolute/clean/historical-source-worktree \
  --control-root /absolute/clean/audited-control-checkout \
  --control-commit "$AUDITED_CONTROL_COMMIT" \
  --qualification /absolute/clean/audited-control-checkout/ci/authenticated_cargo_lock.baseline.json \
  --cargo-lock /absolute/prepared/baseline/Cargo.lock \
  --source-commit "$HISTORICAL_SOURCE_COMMIT" \
  --target-dir /absolute/profile/targets/baseline-workspace-release \
  --evidence /absolute/profile/reports/baseline-workspace-release-cold.json \
  --profile-label workspace_release \
  -- cargo build --locked --workspace --release
```

The runner requires the control root to be the checkout containing the
executed audited runner. It independently requires both worktrees to be clean
at their exact commits, requires the qualification path to be tracked by the
control commit, and binds the control commit/source fingerprint into the
report. The qualification still pins the measured historical root's manifest
digest, lock, cache, and toolchain. This avoids requiring an old measured
commit to contain a qualification format that did not yet exist, without
allowing an untracked or dirty control script/record. Baseline and candidate
must use separate reviewed qualification records; neither may be synthesized
by the profiling run.

Both home arguments are required canonical, external, caller-private roots
prepopulated for an offline build. The profiler runs locked and offline,
creates fresh private source/cache/Rustup/HOME/tmp state beside the report,
refuses to replace any report, transcript, or state path, and removes the
private state after validation. Copy limits are 250,000 records, 4 GiB per
file, 64 GiB per tree, depth 128, path length 4096 bytes, and 1 GiB free after
each copy. Special files and absolute or escaping symlinks are rejected. A
reviewed Cargo cache may contain ordinary Cargo-created hardlinks; it is copied
into invocation-private state and the private writable copy must contain only
single-link files. Cache files must be non-executable on every platform. Other
writable caller-derived inputs continue to reject hardlinks.

The raw profiler has an explicit `--reuse-target` diagnostic mode: reused
targets containing hard-linked files are rejected and the initial target is
content-bound in the report. It is **not** currently qualified warm comparison
evidence. Every profiler invocation recreates and later removes its private
source, Cargo cache, Rustup, tools, HOME, and temporary tree. Reusing only the
target path therefore does not prove reuse of the exact cold execution state;
absolute paths, cache contents, and filesystem metadata can differ and cause
Cargo invalidation.
Allowed manifest paths are remapped into the private source snapshot, and
`--target` accepts target triples rather than paths. Keep the emitted JSON
report, JSONL Cargo
message stream, stderr log, and Cargo timing HTML together when comparing two
revisions. A comparison is meaningful only when the report input fingerprints
and Cargo arguments identify the intended source/toolchain change.

`scripts/run_paired_cargo_profiles.py run` defines the intended 48-capture
orchestrator. It requires an operator-selected 64-hex session ID, a private
output root, one reviewed Cargo home for each revision, one shared Rustup home,
and, for both baseline and candidate, an exact clean source root/commit,
audited control root/commit, tracked qualification record, and authenticated
external lock. The revision-specific locks and Cargo caches may differ, but
each must remain exact within its 24 captures. Lanes, Cargo arguments, Rust
1.93.1, and `jobs = 1` are closed inside the runner; it has no arbitrary-command
surface. Qualification is currently fail-closed before session creation or
Cargo execution with
`profile_evidence.kernel_write_isolation_unavailable`. Same-UID build children
could otherwise transiently mutate source, tools, or reviewed inputs and
restore their bytes between parent checkpoints. A future qualifying runner
requires a separately reviewed Linux Landlock, seccomp, and subreaper helper
whose exact policy and proof are authenticated in a new closed report schema;
schema v4 does not carry that proof. Its intended immutable order for each lane
and repetition is baseline cold, candidate cold, baseline warm, candidate
warm, repeated three times over the four compile-unit lanes. At most the two
intervening cold pair states are live, and Cargo children never overlap.

Any future diagnostic capture under the current format is schema v4. Both
mates carry reciprocal, session-derived pair/capture IDs, ordinals, revision
role, lane, repetition, and the retained state/target device-and-inode
identities. They reference the same adjacent, exclusive, compact-canonical
cold-final receipt by exact byte length and SHA-256. That receipt binds the
cold input digest and final execution source, mutated private Cargo cache,
Rustup, tools, HOME, temporary tree, and target. Before warm execution the
runner reauthenticates the receipt, held roots, caller
source/control/qualification/lock/tool identities, and exact seven-tree
continuation. A caught failure invalidates the whole session and cleans state
still held by that live runner. After an abnormal process exit, use only
`run_paired_cargo_profiles.py recover --session-id <64hex> --output-root
<private-root>`: recovery refuses a live lease, validates the available
markers, permanently marks the session unusable, and reports retained paths.
It deliberately never deletes them because a same-UID process can forge stale
path markers after the original process dies. The operator must inspect and
remove abandoned private trees manually. `TODO:` safe automatic recovery needs
an activation digest or external capability unavailable to the crashed
process before it can authenticate deletion authority.

`scripts/compare_cargo_profiles.py` accepts exactly 24 reports per revision.
For schema v4 it independently requires ordinals 1 through 48, the fixed
schedule, one session, derived IDs, reciprocal mates, non-overlap, one adjacent
receipt per pair, cold-empty targets, exact cold-final/warm-initial state, and
complete source, control, qualification, cache, toolchain, host, environment,
lock, manifest, Cargo-log, and compiler-unit identities. Only then does it
apply zero compile-unit growth, at most 5% median regression in wall time,
child CPU, and target bytes, plus strict compiler-work improvement for the
daemon, CLI, and workspace-release lanes. Linux `ru_maxrss` remains recorded
as a diagnostic but is not a schema-v4 qualification metric: `wait4` does not
measure a concurrent Cargo process tree as one memory peak. Even a structurally
complete schema-v4 set always remains invalid with
`profile_evidence.kernel_write_isolation_unavailable`; it cannot become
qualifying by adding an unrecognized sentinel. Schema-v3 reports remain
useful diagnostics but always emit
`profile_evidence.cold_warm_pair_receipt_unavailable`; adding an ad-hoc receipt
field to schema v3 is rejected.

Schema-v4 reports also bind their exact invocation-private source root for
Cargo package-ID interpretation. Only an absolute canonical `path+file` URL
inside that root is normalized to `/workspace/<repository-relative-path>`;
the complete relative path, fragment, and canonical percent encoding remain
in the unit identity, while registry and Git IDs remain byte-for-byte
unchanged. Escaping, ambiguous, or non-canonical local URLs fail instead of
being merged. This removes only the random per-pair source prefix and still
keeps two local packages with the same name and version as distinct units.

Retain the complete `paired-<session-id>` directory as one evidence unit. The
compact canonical report-set manifest is a closed, path-sorted inventory of
the session and pair markers, all 48 reports and their adjacent JSONL/stderr
streams, and all 24 cold-final receipts; the completion marker binds the exact
manifest bytes and SHA-256. Lease files are structural runtime controls, not
sealed qualification evidence. Do not rename, separate, re-bundle, or
regenerate individual members because relative paths, byte lengths, and hashes
are authenticated. Write the comparator result through its exclusive
`--json-out` reservation in an existing canonical directory outside the paired
session; it refuses collisions, symlinks, and paths inside the evidence tree.
A failed, recovered, incomplete, or
`session.unusable.json` session is never qualifying. No trusted long-term
paired-profile upload is currently claimed. If an independently reviewed
archive is uploaded to Actions, retain those exact archive bytes separately;
before its artifact ID expires, re-upload only the same bytes and publish the
new immutable positive-decimal ID with a fresh reviewer record and signed
control commit. Changed archive bytes are new evidence and require a new
review and profiling session.

The external target and report bundle are intentional mutable outputs. Input
reads may update filesystem access times. The profiler provides path isolation,
not an OS sandbox: transitive helpers selected from the recorded PATH and
hostile processes already able to address unrelated absolute paths are outside
the guarantee. The legacy `scripts/profile_build.py` named-scenario wrapper now
uses the same snapshot boundary, but authoritative evidence remains schema-v3
output from `scripts/profile_cargo_build.py`.

### Featured checks
- `check_rust_1_92_lints.sh` – runs `cargo check` with the Rust 1.92 lint set (including the new never-type fallback and macro-export checks) so stricter diagnostics surface before CI.
- `check_nexus_cross_dataspace_localnet.sh` – runs the Nexus 12-peer cross-dataspace proof on ten fresh deterministic seeds (`nexus-cross-dataspace-v1-seed-00` through `-09`). Each seed is a separate network/test process with no retry, and the launcher rejects missing or zero-test transcripts before publishing exact 10/10 completion accounting. Production release also invokes the launcher's ignored `--cross-dataspace-fault-soak` path, whose validated duration is exactly 7,200 seconds.
- `check_sumeragi_v2_multilane_release_inventory.sh` – statically pins the exact autoscale A/B/A and rotating-validator Native AMX four-peer test names, requires ordinary test attributes without `#[ignore]`, and verifies that the production release runner invokes their mandatory zero-skip launcher.
- `check_sumeragi_formal.sh` – runs the fail-closed serialized Sumeragi v2
  release gate. It validates the proof ledger, runs every deductive module
  with the pinned TLAPM backends and fingerprints disabled, and then validates
  fresh source- and log-bound proof evidence before any bounded checks.
  The remaining stages run pinned TLA2Tools counterexample searches, normalize
  and replay the checked-in TLC witness against the production reducer, run
  the exact seven-test fast network-simulation inventory, and verify the
  source-linked production core with pinned Verus and `--no-cheating`. The
  nightly workflow additionally runs the sole ignored test, the 100,000-height
  chaos simulation, through
  `scripts/formal/run_sumeragi_v2_harness.sh`. The retired Sumeragi v1
  Apalache and expected-failure corridors are not release evidence.
- `check_swift_spm_validation.sh` – exercises `IrohaSwift/Package.swift` with the bridge present and with the bridge intentionally missing. The complete artifact must build and the missing-artifact case must fail with the mandatory-bridge diagnostic. Writes a summary + logs under `artifacts/swift_spm_validation`.
- `check_swift_pod_bridge.sh` – requires CocoaPods and runs strict Release
  `pod lib lint` against `IrohaSwift/IrohaSwift.podspec` while an authenticated
  `NoritoBridge.xcframework` is present. Missing tooling or artifacts fail the
  lane. This is a structural lint only; native CocoaPods delivery remains
  blocked until the podspec has a reviewed vendored-XCFramework archive path
  and downstream install evidence.
- `check_walletless_follow_bundle.sh` – repackages the walletless follow-game static bundle and asserts the tarball + `.sha256` sidecar exist. Use this in CI before publishing via the content lane workflow.

## Cargo `build-dir` decision

Rust 1.91 stabilised the `[build] build-dir` option, which allows relocating
`target/`. The workspace baseline is now Rust 1.92, but we audited the CI
wrappers and decided **not** to override this
setting:

- `ci/check_sorafs_fixtures.sh` exports `target/go-cache`, `target/go-mod-cache`,
  and other Go workdirs when it runs the cross-language chunker suite
  (`ci/check_sorafs_fixtures.sh:72-85`). Moving the build directory would break
  those cache paths as well as the `TMPDIR` wiring that assumes they live inside
  the repository.
- `ci/check_norito_enum_bench.sh` writes Criterion artefacts to
  `${ROOT_DIR}/target/criterion` so downstream tooling can scrape the JSON/HTML
  reports without extra configuration (`ci/check_norito_enum_bench.sh:6-27`).

Other scripts (Swift dashboards, Android docs, etc.) stream intermediate files
into `target/` for the same reason: shared caches and human-readable locations.
To keep CI deterministic, **do not** set `[build] build-dir` in
`.cargo/config.toml` and avoid committing `CARGO_TARGET_DIR` overrides. If you
need a custom build directory for local experimentation, export
`CARGO_TARGET_DIR` in your shell session but reset it before running any
`ci/check_*` script.
