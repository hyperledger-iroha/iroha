# Local Taira release preparation

Run the native CLI checks, build the four AArch64 Linux executables, and capture
read-only copies through one maintained command. This replaces per-release local
build and capture scripts. Python 3.11+, Git, the repository Rust toolchain,
cargo-zigbuild, Zig and an existing warm Cargo target directory are required.
Native checks also require executable `lsof` at `/usr/sbin/lsof` on macOS or
`/usr/bin/lsof` on Linux. Both full and focused gates reject a missing or
nonexecutable inspector before compilation; install this prerequisite first.

Both doctor scopes require `GET /readyz` to return HTTP 200 with the exact
plain-text `Ready` response. A healthy status or mounted MCP route does not
substitute for admission readiness. Failed readiness reports only a bounded
machine error code; arbitrary upstream message or data fields are omitted.

The compiled `iroha taira doctor` checks `GET /v1/accounts/faucet/policy` in
both basic and full scopes without a client configuration or authentication.
A successful response must contain the exact canonical V1 policy. Missing
routes, malformed policies, unrelated forbidden responses and upstream failures
fail the check. The explicit disabled-faucet response produces a warning that
funding is unavailable; public-reset qualification still requires an enabled
HTTP 200 policy. Discovery does not establish signing trust: funding operations
continue to require independently trusted issuer and issuance inputs.

Run only the early native gate:

    python3 scripts/taira_release.py check

For an ordinary Mac client using the exact deployed source, create the
owner-private `target/taira-macos-client` directory once and reuse it. After the
candidate is signed, build only the normal Musubi executable:

    python3 scripts/taira_release.py prepare-client \
      --expected-commit FULL_SIGNED_COMMIT \
      --expected-signer FULL_SIGNER_FINGERPRINT \
      --output-dir /absolute/iroha/target/client-observations/ATTEMPT

This separate fixed lane uses the existing signed Git-object capture and source/
Cargo locks, the captured Rust toolchain, Apple linker and native jobserver. It
excludes worktree edits and inherited compiler hooks. `request.json`, the Cargo
JSON log and `result.json` bind the commit, source snapshot, compiler/linker and
exact copied `musubi` hash. Run that retained executable for the public workflow;
its package-version display alone does not prove source identity. This is an
ordinary client build, with no network, keys, deployment or qualification step;
Musubi remains outside the four-binary validator import contract. Existing
outputs are never replayed or overwritten. On failure, inspect the retained log
and select a fresh observation directory while reusing the same Cargo lane.

Linux development checks default to the installed LLVM 18 compiler and linker;
macOS keeps the system Apple linker. Linux requires executable
`/usr/bin/clang-18` and `/usr/bin/ld.lld-18`. Missing or nonexecutable tools fail
before compilation, with their exact paths in the diagnostic. Install `clang-18`
and `lld-18` with the platform package manager first; there is no automatic
fallback. To diagnose with the system linker explicitly:

    python3 scripts/taira_release.py check \
      --target-dir /absolute/existing/development-lane \
      --native-linker system

The runner verifies `/usr/bin/clang-18` and `/usr/bin/ld.lld-18` against their
fixed canonical installation paths, checks executable custody, and reports
their paths and SHA256 digests. The standalone `scripts/taira_release_check.py`
entry point accepts the same option. Switching from `system` to `llvm`
invalidates Cargo fingerprints and can rebuild dependencies once in the
existing warm lane; keeping the same selection reuses that cache. Switching
back invalidates it again. Linker timing alone does not establish end-to-end
build or release qualification time.
`llvm` is rejected on macOS. Authenticated `prepare` accepts the same
`--native-linker` selection and binds the resolved compiler/linker paths, bytes
and native environment into its request. Resume revalidates those identities.
The native selection is independent of the explicitly pinned Zig shipping tools.

For a diagnostic that must survive its launching terminal or tool session, supply a
fresh absolute session path (it must not already exist):

    python3 scripts/taira_release.py check \
      --session-dir /absolute/private/check-20260922
    python3 scripts/taira_release.py check-status \
      --session-dir /absolute/private/check-20260922

`check` returns after starting a detached worker. The worker runs the same check
and owns `check.log`, a canonical `request.json`, `started.json`, and a final
`result.json` in a new 0700 directory. Records are 0400 and the log is 0600. The
request records diagnostic options, not the inherited environment or credentials.
`--focus-regression`, `--native-check-scope`, `--native-linker` and the existing
warm-lane selection work the same way in background mode.

`check-status` prints compact JSON and starts no work. `request_path` points to
the immutable full request, and `focused_regression_count` reports the number of
explicit selectors (zero for an unfocused check); the selector list is not repeated.
Exit status is 0 for `passed`, 2 for `running`, and 1 for `failed` or `incomplete`.
Running means the worker or an inherited child still holds the session lock. A missing final result after all
holders exit means incomplete, including worker interruption; a recorded PID
never decides status. The existing Cargo lane lock remains inherited throughout
native work. No status command kills, restarts or resumes a process. Inspect the
log before explicitly starting a fresh session after failure or interruption.
These records are mutable-source diagnostics; `prepare` does not accept or reuse
them as immutable release qualification.

Before signing an immutable release, use an exact focused diagnostic in the same
warm development lane:

    python3 scripts/taira_release.py check \
      --focus-regression core=sumeragi::node::tests::idle_chain_never_advances_and_real_work_survives_restart

Repeat `--focus-regression HARNESS=EXACT_TEST` for more selected regressions. Requested
`mv`, `mv-ebr`, `mv-map`, `mv-admitted-map` and `concread` tests compile and run
first, before configuration or the larger Core/CLI graphs. The runner finishes
and releases those copied executables before compiling configuration and the
remaining requested harnesses. Mandatory configuration checks gate that second
phase and remain required even for a portable-only diagnostic. Names must already belong
to the chosen `--native-check-scope`; unknown or repeated selections fail before
Cargo starts. Independent failures are aggregated; dependent network tests run
only after those checks pass. This mutable-source diagnostic writes no release
qualification checkpoint. Each phase reports its own Cargo feature graph; an
early pass does not qualify the later graph. `prepare` has no focus option and
still requires its complete immutable gate. Omit the option to run the normal
development gate. Reuse the same warm target across both phases; earlier failure
feedback does not imply a shorter total build when Cargo feature sets differ.

The CLI regression selection runs as one serial native test process, using exact
test names. This reuses immutable genesis fixtures instead of rebuilding them in
a new process for every test. The gate requires every selected result exactly
once and reconciles the complete result count with the process outcome; ignored,
missing, unexpected or malformed results fail qualification. A failed or aborted
batch reports unsuccessful and unexecuted tests without replaying successful
ones. Long batches emit progress updates. Configuration and mandatory startup
checks still run first, and node compilation and network fixtures remain later
steps. Both focused diagnostics and the complete gate use this CLI execution
path; other native harnesses retain their existing isolation.

Network observation tests run before shipping binary compilation. Selecting only
these tests requires no node binaries, four-validator workspace, or eight-GiB
runtime storage reserve. A failed observation stops before shipping compilation.
Selecting the beacon workload checks its private external workspace before
source audits or compilation: the directory must be owner-only mode 0700, outside
Git, with direct directory ancestors that reject group and world writes. Runtime
network tests also require eight GiB free before compilation and recheck capacity
before starting peers. The beacon workspace is revalidated at execution.

Prepare binaries from an explicitly selected signed commit in the optimizations repository:

    python3 scripts/taira_release.py prepare \
      --expected-commit FULL_SIGNED_COMMIT \
      --expected-signer REVIEWED_SIGNING_KEY_FINGERPRINT \
      --output-dir /absolute/private/output-for-this-build \
      --zig /absolute/real/zig \
      --zig-sha256 REVIEWED_ZIG_SHA256 \
      --cargo-zigbuild /absolute/real/cargo-zigbuild \
      --cargo-zigbuild-sha256 REVIEWED_CARGO_ZIGBUILD_SHA256

Use independently reviewed tool digests and the full signing-key fingerprint
(GPG uppercase hexadecimal, or SSH SHA256 form). A valid signature from another
locally known key is rejected. Paths must be absolute and contain no
symlinks; PATH must resolve cargo-zigbuild to the supplied executable. Source
verification binds the maintained helper scripts to the supplied signed commit.
Git replacement refs are disabled. Every `BUILD_SOURCES` controller file is checked
against its signed Git blob and executable mode, independently of the mutable
index and flags that conceal local edits. Imported controller modules must come
from those checked paths; additional checkout modules cannot enter the controller.
Unrelated staged, unstaged and untracked work stays untouched and is never copied
into the build. Gitlinks retain their signed mode and commit in the capture and
remain empty there; worktree submodule contents are excluded. There are no
embedded tool digests or release-number-specific paths to update.

Fresh preparation and resume use the same source admission: the selected repository
must be on `optimizations`, and `--expected-commit` must name the exact signed Git
commit with the supplied full signer fingerprint and matching controller sources.
The selected commit can differ from HEAD, so unrelated commits already made on
`optimizations` do not enter a new build. The command does not move HEAD, modify
the index, or require another checkout.
It reads the selected commit's Git objects into a private, read-only source
capture under the selected Cargo target's `taira-release-sources/`. It creates no Git repository,
worktree or branch. Both native checks and the Linux build consume this capture;
One explicit `source/target` binding points to the selected existing warm Cargo
target for native fixture output; source inventories verify this binding without
traversing generated files. Native fixture processes also run from that external
target directory. The snapshot covers signed Git entries; the output binding is
recorded separately as `source_output_target`. Every signed source path remains
read-only. Private Kagami signing fixtures use a canonical native temporary
directory with mode 0700 and key files with mode 0600; both scopes exercise
their round-trip and rejection controls without writing to the source capture.
Subsequent
checkout edits, merges or HEAD changes cannot mix source versions into
the build. Native test selection is loaded from the captured gate helper, including
a resumed check after the checkout has changed. Resume additionally authenticates
the recorded request and captured bytes. Unrelated HEAD advancement is allowed
before fresh preparation and resume; a different branch, signer, or executing
controller is rejected before source capture. Changes to controller files require
a preparation selecting the signed commit containing those exact controller files.

Each selected warm Cargo lane has one stable source path. A lane-wide lock covers
capture refresh, native checks, Linux compilation and artifact capture, including
an active child if its launcher exits. Source replacement occurs only between
preparations. Unchanged files and complete unchanged directory subtrees retain their timestamps.
Directory watches in native build scripts therefore remain fresh when only
unrelated source changes. Added, removed, renamed, mode-changed, or edited
descendants invalidate their ancestors. Routine releases can
reuse Cargo's cache. Interrupted source publication is recoverable; previous
source directories and unfinished copies remain retained alongside the current
capture.

Cargo can retain dependency records pointing at an older source directory even
when the selected manifest changes. Before compiling, preparation inspects local
package records under Cargo's profile locks. Native checks inspect only the
debug profile family; Linux release builds inspect only the release profile
family, including their host build-script records. One family's admission never
retires the other's reusable fingerprints. Records for another source tree are
retained under `taira-release-cache-retired/`, outside Cargo's active fingerprint
lookup. Compiled outputs and registry/Git caches remain in place. Current-source
records are reused. After building, the same admission must pass without repairs;
Cargo's profile locks remain held through artifact capture. The regression suite
reproduces the stale host build script with two real source directories and proves
the corrected build executes the new source.

`check` defaults to the existing sibling `.taira-testnet-build-targets/routine`
development lane. Set `TAIRA_TESTNET_CARGO_TARGET_DIR` or `--target-dir` to select
another established development lane; when both are set, they must agree.
`prepare` defaults to the checkout's existing `target/` release lane and ignores
the development-only environment override. Its `--target-dir` must select an
established release lane. The commands enforce separate lane ownership: mutable
development checks cannot use a captured release lane, and authenticated
preparation cannot use the routine development lane. Preparation uses the
unchanged release profile and six jobs for exactly iroha3d_taira, iroha,
sorafs-node and kagami. Preparation selects the Rust toolchain from the captured
`rust-toolchain.toml`, then runs Cargo from `/` with the captured manifest and
`.cargo/config.toml` explicitly selected. A persistent config-free Cargo home
under the project target reuses the existing registry and Git caches. Ancestor
and home Cargo configuration cannot override these inputs; a root-level Cargo
config stops preparation with an actionable error. The captured Zig driver and
installed sccache remain in use. No target or cache is cleaned or replaced.
Compiler overrides, interpreter hooks and runtime credentials are not forwarded.
The native gate receives the same source, toolchain and explicit target directory.

Both scopes also verify that idle governance sweeps create no execution fragment,
while successful and failed due sweeps retain their effects and audit records.

Both scopes first verify that fresh catalog fixtures authenticate their intended
geometry during construction and retain their explicit network identity. A later
runtime update cannot replace the original storage catalog.

Both native qualification scopes require certified catalog and bootstrap parameter
commit and recovery tests, plus rejection of changed parameters or mismatched
runtime effects after staging. The four-validator catalog test separately proves
the committed topology and transaction history survive restart and full replay.

Both scopes also require the generated validator configuration projection and
occupied-runtime recovery tests. The predecessor requires exactly five ordered
runtime roles: `iroha3d`, `config`, `genesis`, `genesis_hash`, and `validator_unit`.
Each has an explicit source revision, path, digest, size and mode. CLI, Kagami and
SoraFS are not predecessor validator dependencies; an eight-role predecessor
record is rejected. The configuration selector and exact process argv are bound
separately. An initialized installation may therefore retain artifacts from
different releases without treating its configuration revision as its executable
revision. Candidate artifacts still use one canonical release directory.

After verifying the complete native Cargo output set, a bounded owner-private
ledger records only final test executables and retires recorded superseded outputs
before checking copy capacity. Retirement runs under Cargo's locks after exact
inode checks and an OS open-file check; a later copy failure leaves the current
verified Cargo outputs intact.
The first run only records current outputs; unrecorded files, production binaries,
libraries, object files and warm compiler caches are retained. Busy files and
inconclusive or failed runtime `lsof` checks cause retention. A private quarantine closes
the old pathname before the final open-file check; interrupted retirement remains
recorded. Retries recover both rename windows using the recorded inode and stable
metadata, recheck open-file status, and never adopt an unrelated replacement. A
full ledger retries pending cleanup before admitting successors, so closing an
old reader restores progress without manual ledger edits.

Temporary executable copies, including non-CLI native network binaries, are
released after their last child exits, on success or failure. The published native
`iroha` CLI snapshot remains available to operator custody and deployment consumers;
the `cli` test harness is temporary. Exact identity and closed-file checks preserve
replaced or busy copies. If isolation fails partway through a batch, only already
verified copies are cleanup-owned, including an unpublished CLI; incomplete or
unrecorded files are retained. Observations and fixture logs remain. Cargo producers
and Linux release artifacts are outside temporary-copy cleanup.

Before publication, the shared artifact reader rechecks the pinned source bytes
against their captured SHA256 using bounded reads that preserve the stream offset.
This catches same-size edits even when filesystem timestamps coincide. Existing
metadata, path, copied-content and archive-content checks remain mandatory.

Before Cargo, the gate reconciles
the shipping binary table with Cargo manifests and the early compilation targets.
Configuration library and integration tests, CLI, SDK, Torii, crypto, P2P, Core, proof and fixture harnesses,
including all four shipping entry points, then share one Cargo invocation,
resolving the union of their existing default features. Configuration runs first
and fails immediately, including when a native-check checkpoint can be reused.
MV ownership, native archive recovery, and Core, Torii and daemon startup checks run
next; failures are collected across the startup groups before stopping, without
running CLI or network tests. The priority CLI reset-scope control and Torii
admission groups follow and report their combined failures. This passed prefix is
recorded in `pre-network-checks.json` before shipping codegen. The four-peer
fixture's shipping build then selects the authoritative shipping binaries with
their default features, in the same warm target, tool environment and locks,
without a test profile or dev-feature injection. Its Cargo library artifact events
must exclude Core's `iroha-core-tests` and Torii's `test-fixtures`, including
accidental default or normal-dependency opt-ins, before any peer starts. This audit
and the four-peer fixture rerun on every attempt, including checkpoint reuse.
These include bounded regressions for failure reporting and worker teardown under
a held lifecycle operation, plus retained-output recovery through real actor admission.
Live Decision cleanup also exercises the shared runner reconciliation after an idle
runtime turn, before exact acknowledgement can release the Apply fence.
Recovered Decision Fetch checks run real periodic runtime turns before the signed
response arrives and while its persistence is queued, then complete Store,
Validate and the cold Apply handoff. An exact retry retains the original request
owner; unrelated or unauthenticated work cannot claim its coordinates.
After the four-peer fixture, the remaining CLI batch, the canonical Kagami
projection, proof, crypto, transport, consensus and fixture selections run and
report their combined failures. Only then does preparation record the complete
census in `independent-checks.json`. Test copies whose selected census already
completed are released before shipping codegen. Shipping targets without selected tests provide actual
compilation evidence, with no invented test passes. The native production build
uses the same four shipping packages and binaries, plus the ordinary `iroha3d`
fixture launcher; the four-peer test continues to launch that ordinary binary.
Before the first running launch, the fixture uses that daemon and each final
staged configuration to initialize consensus records offline, then reconcile
the bounded public receipt through the read-only check without inherited signer
descriptors. Both actions must identify the same genesis, key, instance and
record custody. Every running launch and restart omits the fresh-key assertion.
The Linux release command and its production features remain unchanged. Proof
harnesses are not rebuilt separately after the network test. This reduces repeated
dependency work; it does not promise a fixed build duration.
The fixture checks read the public Taira Nexus profile without runtime inputs
and verify that collection decoding preserves declared configuration defaults
while rejecting malformed values.

Rerun the exact same `prepare` command and output directory after interruption.
The command locks that owner-private preparation directory, checks that its
recorded inputs still match the fixed signed source capture and tools, and resumes locally:

- Completed native checks are reused for those exact inputs unless foreign
  local-package fingerprints had to be retired.
- After a shipping-build, capacity or four-peer failure, the exact passed
  pre-network prefix is reused: configuration, shipping codegen, the four-peer
  fixture and the deferred census run again. A complete independent pass is
  reused only with its exact census and copied test artifacts. A changed census
  or artifact retires the affected checkpoint into the new attempt before any
  selected test reruns; fingerprint retirement retires all three.
- A failed or interrupted build runs Cargo again in the same warm target. Cargo
  reuses its cache; each attempt gets a fresh private log and capture directory.
- A completed read-only capture is revalidated and reused without running checks
  or Cargo, including a crash before the final result was published.
- Changed input identity or a modified captured binary stops with a specific
  error. Active preparations retain their lock; a second command stops promptly.

The command reports stage durations and emits elapsed time, compiler-output size,
and the log path every 30 seconds during Linux compilation. It does not repeatedly
hash source or artifacts while reporting progress and does not impose an arbitrary
cold-build deadline. Captured source, tools and artifacts are checked at actual consumption
and reuse boundaries. Runtime secrets remain excluded from the child environment.

On a failed Linux build, the error includes the first bounded compiler or linker
diagnostic found in that completed log; the full output remains private.

Before initial source capture, local admission counts the signed Git blobs' exact
byte sizes without reading unrelated worktree files.
Before compilation, it groups requirements by filesystem and checks an 8 GiB
Cargo working-space floor plus 256 MiB capture headroom. Before capture,
it checks the exact binary-copy bytes plus that headroom. The build floor is an
operational minimum, not a prediction of Cargo's peak use. This local check cannot
observe a remote guest's sparse backing disk. Run the deployment capacity check
below on the guest and its backing host. No cache or output is deleted
automatically, and the warm Cargo target is never replaced with a new lane.

The output directory contains read-only `request.json`, `pre-network-checks.json`,
`independent-checks.json`, `checks.json`, and `result.json`, a persistent private
`session.lock`, and numbered `attempts/`
directories. Failed attempt logs and partial captures stay available. Successful
captures contain four 0500 executables and a 0400 `capture.json`; its artifact paths
are returned in `result.json`. The successful attempt, capture and top-level output
directories are 0500. The mutable Cargo binaries remain in place. Existing unrelated
output directories cannot be adopted as resumable preparations.

This result remains a local build observation with `release_qualified=false` and
`deployed=false`. It is not an authenticated prebuilt-provenance manifest accepted
by `run_release_pipeline.py`, and local resume does not resume a deployment journal.

Canonical release signing remains in run_release_pipeline.py. Controller import
and native public-reset source-manifest, assemble, authorize, preflight and apply
remain separate operations under their existing authority. This helper accepts
no runtime keys, tokens, SSH, import, activation or publication options.

Validate the local orchestration without Cargo or network:

    PYTHONPATH=scripts python3 -B -m unittest discover -s pytests/scripts -p 'test_taira_release*.py'

The gate's existing selection and diagnostics are documented in
[Taira CLI release checks](taira_release_check.md).

## Transferring a prepared release

Use [the maintained transfer command](taira_release_transfer.md) to import a
completed preparation's four binaries and exact signed source into the approved
MacStadium guest. It validates the preparation and checks both physical backing
and guest capacity before payload writes. Completed transfers are revalidated on
retry; an SSH or storage failure does not require rebuilding unchanged artifacts.
The command publishes verified binary/source receipts and leaves activation to
the native deployment workflow below.

## Preparing validator configuration for a public reset

Generate the fresh four-validator Taira bundle with the qualified native Kagami
on the approved Linux validator host. Keep its private output outside Git at the
same absolute path throughout installation and operation. Project each generated
validator through the same-revision native CLI using an inherited owner-private
descriptor:

    iroha taira public-reset materialize-validator-config \
      --config-fd 198 \
      --localnet-dir /absolute/private/generated-network \
      --validator taira-validator-1 \
      --network-id REVIEWED_CHECKED_NETWORK_ID \
      --genesis-file /srv/taira/taira-validator-1/releases/COMMIT/genesis/genesis.json \
      --operator-public-key REVIEWED_CANONICAL_OPERATOR_PUBLIC_KEY \
      --torii-bind-address 0.0.0.0:8080 \
      --trusted-proxy-ip 192.168.64.1 \
      --output /absolute/private/taira-validator-1.toml

Descriptor 198 must already identify the corresponding generated peer config;
the command does not open a private input by pathname. It verifies the generated
public genesis identity, maps all eleven mutable paths into the validator's
reset-managed state directories, sets explicit snapshot storage, and binds the
installed signed genesis and operator-authentication key. It rejects inherited
configuration, changed source paths and preexisting output. It emits no private
configuration to stdout. The required `--torii-bind-address` selects a canonical
IP and nonzero port; the port must equal the generated Torii port. For the
MacStadium deployment, generate with `--bind-host 127.0.0.1` and project Torii to
`0.0.0.0:8080` through `0.0.0.0:8083` for the four corresponding validators.
Pass the approved Mac-to-guest proxy address explicitly with
`--trusted-proxy-ip 192.168.64.1` for this deployment: MCP and per-validator
routes connect directly from that hop, while the shared guest edge uses
loopback. Other deployments must supply their own observed proxy host address.
The repeatable option accepts individual canonical unicast IPs, installs exact
`/32` or `/128` trust entries alongside loopback, and grants no rate-limit bypass.
The proxy must supply the socket-observed client address in `X-Forwarded-For`.
P2P listeners and advertised peer addresses remain unchanged. The generated
onboarding key, faucet key, public rANS
table and `nexus.registry.manifest_directory` paths remain in the configuration,
so their original directory must remain available on that host. The manifest
directory must be exactly `lane-manifests` under the generator directory; a
registry cache overlay is rejected. Native signing and startup bind its semantic
policy digest to signed genesis. Retain and revalidate the generated public
manifest receipt for exact byte custody; the reset inventory does not declare a
separate manifest artifact.

Assembly, authorization and forward preflight require every candidate faucet to
be enabled, with authority, canonical asset and quantity exactly matching the
independently signed intent. This policy check reads the pinned configuration
without opening faucet signer files.

Derive the complete public identity bundle using the maintained CLI:

    iroha taira public-reset prepare-public-inputs \
      --localnet-dir /absolute/private/generated-network \
      --intent /absolute/private/topology-intent.json \
      --output-dir /absolute/private/public-inputs

The closed `iroha.taira.public-reset.topology-intent.v1` contains topology, paths
and explicit authority, including required `sumeragi_assert_fresh_key: true` for the
new genesis. Native `prepare-topology-intent` requires the explicit
`--sumeragi-assert-fresh-key` argument; retained predecessor custody never supplies
that assertion. Computed release/config/artifact pins and generated
beacon plans are not fields. Native validation extracts the
canary public identity from its exact onboarding request and validates the signed
genesis against the generated raw manifest. The command atomically writes five
public artifacts: `genesis.json`, `genesis.signed.nrt`, `genesis.hash`,
`canary-onboarding-request.json` and `public-inputs.json`, with mode0644 inside a
mode0700 directory. The typed record binds `raw_manifest_sha256` and distinguishes
the native consensus genesis hash from the signed wire's SHA256. An incomplete
five-file bundle is rejected; prepare a fresh complete output. Repeating an
identical complete request verifies the retained bundle without replacing it.
The explicit `--canary-public-key PATH` alternative is mutually exclusive with
`--intent` and reads only that public key.

Derive the fresh beacon request and exact per-validator credential paths from the
same topology intent and public bundle:

    iroha taira public-reset prepare-beacon-inputs \
      --intent /absolute/private/topology-intent.json \
      --public-inputs /absolute/private/public-inputs \
      --output /absolute/private/beacon-inputs.json

Use the authenticated same-revision unit renderer for each returned final-unit
entry, preserving its initial runtime-key and mint-finality-seed paths and using
the exact native `credential_path` with `--global-beacon-credential` and
`--config-file beacon.toml`. The [maintained retry caller](taira_retry.md) verifies
the pinned renderer and initial units before rendering these four final mode0644
units. The native request is not hand-authored JSON.

The signed current inventory binds the assertion in its bootstrap execution plan.
Before the first persistent start, the native dispatcher invokes the pinned daemon's
offline safety-record initializer and retains request-bound completion. An existing
initialization intent permits read-only checks only. Persistent units and every later
restart omit the freshness flag; see the source-coupled
[record provenance runbook](../../specs/runbooks/sumeragi_taira_reset.md).

`public-reset assemble --intent PATH` and `authorize` require the same
`--public-inputs DIR`, `--beacon-inputs PATH`, four ordered
`--beacon-validator-unit` paths, runtime client, four validator client configs,
operator key, onboarding token, initial validator units, edge unit, and known
hosts. Full scope also requires its Inrou stage. Native assembly independently
rederives the source, credential joins, signed genesis, beacon request, and seat
map before signing. Apply receives only admitted runtime inputs.

The same-release artifact closure includes Kagami. Reset installs no epoch
maintenance worker; old worker state or service files reject host preflight.
The current production epoch boundary retains the incumbent authority.
See the [maintained retry caller](taira_retry.md) for the current path records
and preparation order.

The signed genesis must leave room for onboarding, funding, the canary's real
Ordinary transactions, real DKG completion, and the
certificate installation before the first mandatory beacon pulse. Finalization
uses the authenticated observed height. The sole threshold-key certificate uses
signed Ordinary admission with exact next-height and current-roster quorum
checks. Supported public prepared transactions use signed Ordinary single-route
admission; unsupported multi-route intents fail before durable acceptance.
The certificate must be committed on all four validators, followed by all four
`BeaconActivate` provider installations before restart proof. Epoch retention
observes complete authenticated Retain transitions on finalized workload
blocks; it never creates empty blocks.

Validator client settings can reference the native-generated
`runtime/taira-runtime-signers/peerN.private_key` sidecar through
`account.private_key_file`. Use the exact checked `network_id_file`, account
`chain_discriminant = 369`, and each validator's private Torii origin. Extract the
canonical public key from its generated public manifest account with the native
`iroha tools address convert ACCOUNT --profile taira --format public-key`.
This representation requires a single-signatory account and rejects multisig
controllers. No private configuration parsing is needed to construct these
public fields and file references; native loading validates the key pair.

The consumer endpoint is `https://taira.sora.org/`. Native validator clients use
the four ordered guest sockets `http://127.0.0.1:8080/` through
`http://127.0.0.1:8083/`, equal to their admitted probe origins. Successor topology
derives those origins from the exact daemon configuration and retained probe
sockets; predecessor public aliases remain inert signed custody metadata. The
canary client continues to use the public endpoint.

An exported deployment trust profile declares its observer routing explicitly.
The Taira exporter binds guest-local observers to the common signed SSH host
identity of all four validators and the edge. Dataspace verification checks that
identity through the fixed public host-key file before creating any peer client;
run this operator workflow on the admitted Linux guest. Remote HTTPS observer
profiles use their separate explicit routing mode. Neither mode substitutes
repeated public-root reads for four independently authenticated validators.

Each candidate validator includes eight exact artifact roles, including same-release
Kagami and the `validator_unit` artifact at
`systemd/<systemd_unit>` with exact mode 0644. Assembly requires its bytes to
match the explicit validator unit input and digest. Reset execution durably
retains the prior unit, records publication intent, atomically installs the
candidate unit and records the exact service-manager reload. Interrupted forward
and rollback publication resume only from that durable evidence. An occupied
validator additionally signs its required prior `service_state`: `running`, or
`stopped` with the independently selected state-root device/inode. There is no
implicit state or fallback from a failed running-process check. Both modes retain
all exact prior artifact, loaded-unit, selector and custody checks. Stopped mode
also proves no service job, PID, populated cgroup or escaped state reference.

Reset retains the original state inode at
`<reset_guard>/rollback/<authorization_nonce>/state` by same-filesystem rename;
it does not copy old ledger contents into the newly initialized chain or create
an off-host backup. Approval must identify the old/new genesis and resulting
active-state loss. Rollback before deployment proof restores the old unit,
selector and retained state. Running mode proves the restored old process;
stopped mode stays stopped and proves absence, without claiming recovery or
health. Cached and conservative rollback use the same signed state. Cleanup
protects the selected prior configuration release and every admitted runtime
artifact root using authenticated occupied-target records. Malformed or
inconsistent prior state cannot authorize cleanup. Proven deployments cannot roll backthrough this workflow, and ambiguous writes require their retained recovery path.

These preparation operations do not authorize replacement of shared network
state. The reviewed inventory, explicit reset authorization, and independently
provisioned trusted host dispatcher and reset guard remain prerequisites for
`public-reset apply`. The candidate cannot provision its own host authority.

## Updating an initialized testnet

`scripts/taira_update.py` updates an existing four-validator deployment from a
completed maintained artifact preparation. Its deployment record binds the
approved SSH routes and host-key pins, network, retained directories and
completed predecessor receipts. Keep that record outside Git and use one
explicit fresh `update-<32hex>` operation for artifact preparation and apply.
The update preserves validator signing custody. Scheduling epochs retain the
incumbent authenticated authority; no separate key-renewal worker is required.

Prepare the exact same-release daemon, CLI and Kagami at the operation's immutable
release path:

    python3 scripts/taira_update.py \
      --prepare-artifacts \
      --deployment /absolute/owner-private/taira/deployment.json \
      --prepared-result /absolute/completed-preparation/result.json \
      --operation update-0123456789abcdef0123456789abcdef \
      --output /absolute/owner-private/taira/artifact-output

Review the deployment plan with `--plan-only`, then apply using the same
operation and a fresh output path:

    python3 scripts/taira_update.py \
      --deployment /absolute/owner-private/taira/deployment.json \
      --prepared-result /absolute/completed-preparation/result.json \
      --operation update-0123456789abcdef0123456789abcdef \
      --output /absolute/owner-private/taira/update-output

`--plan-only` writes the concrete plan locally without contacting the host.
Artifact preparation creates the exact same-release daemon, CLI and Kagami
without overwriting existing files. Apply requires all three prepared binaries
and rechecks their native digests, sizes, source and root-owned mode0755
custody. It never creates missing binaries or invokes Cargo. Configuration,
validator credentials and ledger state remain under their native owners. The
updater submits no transactions and accepts no retired worker plan fields.
During guest apply, it reports the phase, elapsed time and owner-private attempt
path to stderr at start and every 30 seconds. A failed or timed-out child reports
that path without printing captured stderr; submission has one bounded timeout.

Artifact transfer, admission and apply share the existing root-owned, mode0600,
empty, single-link `/var/lib/taira-deployment/.deployment.lock` with reset and
retry. The containing directory has root ownership and mode0700; a missing lock
is an error. While holding it, the updater rejects a retained
`.reset-owner.json`, any `/var/lib/taira-epoch-supervisor` path, and any
`/etc/systemd/system/iroha-taira-epoch-supervisor.service` path, including
dangling links. It does not decode or run the retired worker. Retained reset
ownership and obsolete worker state require operator reconciliation.

All four validators must prove the candidate identity and restore their own
stopped retained tips. Every overlapping stopped prefix is checked before
startup. Two fresh samples must each contain at least three Ready validators
agreeing on the stopped cohort's highest committed block hash. Each sample
attempts all four validators and records missing, unready and lagging peers;
stale observations never contribute to quorum. After the public health check,
the updater repeats both quorum samples and checks all four unchanged
processes. Identity, hash, malformed response and process failures stop
immediately; only declared startup transport failures and HTTP 503 are polled.
An idle chain need not create another block. An ambiguous stop admits read-only
reconciliation. A pre-start failure leaves the previous cohort stopped; after
candidate startup, failure contains that cohort without reverting execution
rules, even if failure-receipt publication fails.

After all four stopped checkpoints are recorded, the matching candidate CLI runs
`iroha taira stopped-owner-maintenance` once before unit replacement or startup.
It verifies the live updater parent and its update flock, the retained public plan,
the exact stopped units and state roots, and acquires all four existing signer
slot locks before cleaning stopped native owners. Python passes only public
operation and process identities through a read-only descriptor; the native
custody boundary owns cleanup. The operation retains a maintenance intent,
per-slot receipts and `stopped-owner-maintenance-result.json`. Native maintenance
has a 120-second deadline and its caller a 150-second timeout. Failure leaves
the cohort stopped for inspection and prevents candidate installation or startup.

Local and guest locks serialize updates. Each operation retains its own staging
and evidence paths, so a failed transfer or lock conflict can use the same
completed binaries in a fresh operation after inspection. Failed stages remain
on disk. An interrupted runtime mutation requires recovery before another update;
there is no automatic rollback to earlier execution rules after candidate start.
A successful update emits `next-deployment.json` for the next invocation. Confirm
an application transaction as state-resolved Applied after installation.

For an update that installed all four units and failed after starting the new
daemon, retain the last completed deployment record and pass
`--failed-start-chain /absolute/owner-private/taira/failed-chain.json`.
Use schema `taira.failed-start-chain.v1` with an `attempts` array ordered oldest
to newest. Each entry contains its exact `operation`, a `plan` reference, and
`records` references for `intent.json`, `before.json`, `checkpoint-stopped.json`,
`start-intent.json`, and `failure.json`. Every reference contains the absolute
public-record `path` and its `sha256`; `plan` and `intent.json` bind identical
bytes. Capture only these public records. When appending a failed corrective
attempt, preserve all earlier entries and historical records unchanged.

The chain admits 1–16 distinct operations, with an 8 MiB bound per public record
and a 32 MiB aggregate read budget. Each intent must authenticate the exact earlier
prefix. Installed unit bytes follow the immediately preceding attempt; accepted
health remains the unchanged completed baseline. Every ancestor must have all
four units installed and a recorded startup failure, with no completion or
rollback marker. The guest checks every retained Kura prefix before its normal
stop/checkpoint/start verification. Partial observations remain diagnostic.

Retry the same retained `--prepared-result` after an infrastructure failure; a
new operation does not require Cargo or a source change. Any reused source commit
must retain the exact daemon and CLI package, size, and digest throughout the
chain. A rebuilt binary with a different identity under that commit is rejected.
Every retry uses fresh staging and evidence, preserves the latest authenticated
snapshot and Kura prefix, and repeats all four-validator health checks. It never
promotes a failed attempt to completed health or automatically restarts old code.

Probe failures identify the validator, endpoint and native exit code. Process
observations include PID, invocation and restart count so an unavailable listener
can be distinguished from a restarted worker without exposing response bodies,
configuration or native error output.
Startup and unhealthy observations have a ten-minute limit. Each lagging peer
gets another ten minutes only when healthy observations of the same candidate
processes show that peer's committed height advancing. Another peer's progress
cannot conceal a stalled validator, and a height regression is rejected.
Catch-up has an absolute ninety-minute limit; the host adds a conservative
bounded allowance for staging, final checks and all sixteen possible ancestry
records. The updater returns as soon as
all four peers verify the existing common prefix and readiness. Waiting never
restarts a daemon, rebuilds a binary, requires empty blocks, or adds a fixed soak.

After native start succeeds, `cohort-observation-intent.json` identifies the
read-only observation phase by operation, candidate, updater PID/start time and
the existing update flock's device/inode. A separate observer can verify that
live owner through public procfs and check that no terminal receipt exists.
This records an in-progress rollout; it does not assert four-peer completion.

Validate this controller without Cargo or network:

    python3 -B scripts/tests/taira_update_test.py

## Deployment capacity and retrying an unchanged release

Keep the build identity separate from the deployment attempt. A storage or host
failure does not require another build, source import, or binary transfer when
the retained artifacts still match their successful preparation and transfer
receipts. After a completed native rollback, retain its terminal record and
create fresh deployment custody and authorization for the same artifacts. Never
replay the failed authorization or edit a terminal journal to resume it.

Use the maintained retry command with the retained preparation, transfer and
runtime evidence:

    python3 scripts/taira_retry.py \
      --plan /private/runtime/taira-retry/operator-plan.json \
      --sumeragi-assert-fresh-key \
      --output-root /private/runtime/taira-retry/local-evidence

It allocates a new attempt automatically, preserves completed rollback history,
runs native assembly and authorization, and completes seed continuity and boot
persistence. Repeating it before apply resumes the same operation; after the
durable apply frontier, a real native rollback terminal is required. See
[the retry command](taira_retry.md) for input custody, capacity admission and
public application validation. No numbered retry adapter needs to be edited.

Before preparing a deployment, and again immediately before apply, run:

    python3 scripts/taira_disk_capacity.py --plan /absolute/public-capacity-plan.json

The public JSON plan uses schema `taira.disk-capacity.plan.v1` and an
`allocations` list. Each allocation has exactly `path`, `label`, `bytes`, and
`inodes`. Quantities describe additional allocated space, including concurrently
live temporary files and explicit operating headroom. The helper resolves paths
without following symlinks, groups requirements by actual filesystem, and checks
both available bytes and inodes. It reads no configuration or credentials and
performs no cleanup. Failure returns exit code 2 with required and available
quantities. Success is an observation, not a disk reservation.

For the current four-validator deployment on one physical guest, a fresh attempt
requires `3*A + 2*S + 4*P + 4*R`, plus operating headroom:

- `A` includes the complete artifact sets for all four validators and the edge.
  The coordinator snapshot, host uploads, and installed releases coexist.
- `S` includes the full Inrou stage tree. Its coordinator snapshot and host upload
  coexist with the already retained source tree.
- `P` includes one complete SoraFS store: all three payloads, chunk allocation
  slack, manifest and PoR metadata, index files, and temporary publication files.
- `R` includes one replica's hydrated guest, independent writable root disk,
  application extraction and publication, data lease, ephemeral storage, and
  runtime metadata. All four replicas keep their own runtime files.

The helper's `allocation_bound` and `cohost_peak_plan` functions construct these
byte and inode bounds. See [the allocation contract](taira_disk_capacity.md) for
the persisted metadata limits and backing-volume requirements. Logical SoraFS quotas are not free-space checks. Existing
files are already charged against available space; do not subtract proposed
cleanup until it has actually completed. Check a sparse VM's physical backing
filesystem separately, including its possible additional allocation.

When reclaiming failed attempts, remove only identified obsolete generated
payloads that have no live references and are outside current deployment or
recovery inputs. Hold the deployment coordinator and physical-host action locks.
Retain terminal journals, manifests, cleanup receipts, runtime custody, and the
current artifact set. Repeatedly retaining every large failed upload eventually
exhausts the guest even when the next store fits its logical quota.

Validate the capacity helper without network access:

    python3 -B -m unittest discover -s scripts/tests -p 'taira_disk_capacity_test.py'
