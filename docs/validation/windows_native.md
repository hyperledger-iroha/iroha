# Native Windows diagnostics

## Running the current checks

Use a local NTFS checkout, the pinned x64 MSVC toolchain, Git for Windows and
native Python 3.12. Enable real file and directory symlinks on the runner
before checkout and use Git with `core.autocrlf=false`, `core.symlinks=true`
and `core.longpaths=true`. The longest tracked names can exceed 259 characters
once the runner's checkout directory is included.
If Windows reports error 1314, enable
[Developer Mode](https://learn.microsoft.com/en-us/windows/advanced-settings/developer-mode)
or use a runner with the Create symbolic links right. Rerun the preflight
as the account that will run the tests. The preflight creates file and
directory symlinks, verifies their targets and checks that the Swift bridge
link matches the stage-zero Git entry and its target blob. It needs no
generated Swift output. A WSL share can expose a different reparse tag
even when creating links on NTFS works.

For the full Cargo workspace suite, install Python 3 in the default WSL
distribution as well. The three CLI tests for the Inrou guest's startup
checks run its exact embedded source through `wsl.exe --exec`. The guest
imports `pwd` and `resource` before validating the service version and
volume projection. Check that interpreter with
`wsl.exe --exec env -i python3 -I -c "import pwd, resource"`. The Windows
CLI and release packaging continue to run natively.

A text file containing the Swift bridge target cannot establish native link
identity. The native proof census also rejects removal of that tracked link.
Both source readers check the exact native target spelling before hashing
the Git target bytes. Only the Swift bridge output gets this treatment.
The Python SDK's separate portable manifest also authenticates materialized
Git blobs against the clean index.

The native developer [bundle](../../.github/workflows/devex_native.yml) and
[renewal](../../.github/workflows/devex_renewal.yml) jobs select the full
MSVC toolchain name on Windows, including on runners whose default Rust host
is GNU. Both run the same native link and tool preflight before compilation.
The C# bridge and package-consumer jobs enable long Git paths through
checkout and verification. Their portable manifest authenticates the exact
Git bytes of the materialized Swift link. The native proof census still
requires the real link.

The [platform workflow](../../.github/workflows/platform_native.yml) checks
link creation, the tracked link, filesystem and process owners, SDK workflows
and private keys, instruction execution and delivery. Manual dispatch additionally
runs the consumer groups on `windows_consumer_runner`. The default label is
`windows-latest`. Select an existing larger Windows runner for resource-heavy
builds as needed. To run the same groups from PowerShell at the repository
root, omit `--group` for all groups or repeat it for a subset.

```powershell
$env:RUSTUP_TOOLCHAIN = "1.99.1-x86_64-pc-windows-msvc"
$env:CARGO_INCREMENTAL = "0"
$env:CARGO_BUILD_JOBS = "2"
python scripts/windows_native_consumers.py --check-host
if ($LASTEXITCODE -ne 0) { throw "Native Windows preflight failed" }
python scripts/windows_native_consumers.py --group core --group services
```

| Group | Runtime coverage |
| --- | --- |
| `core` | Kura recovery, FASTPQ, reputation and provider archives, stream-token gateway history and observation, streaming snapshots, shard journals, Sumeragi artifact reads, geometry publication and retry, pipeline, membership, private settlement and ISO storage |
| `cli` | Transaction, billing and Taikai output, key and token custody, release inputs, deployment, host command availability, Inrou and Soracloud bundle replacement |
| `network` | TestNetwork release selection, retained programs, port leases, process lifetime and peer shutdown |
| `services` | Torii webhook, compliance, attachment removal, Taikai publication, ISO and Strict sidecar startup, stream-token issuance, admission, cleanup and recovery, daemon gateway, credentials, signing, receipt inventory and locking, stdin shutdown, full telemetry library with event and developer output |
| `sccp` | Wallet journals, discovery hint corruption and link rejection, keys and private RPC headers |
| `sdk` | Rust SDK private keys and full workflow suite, including file-backed resume and runner leases, plus JavaScript host private-file tests |
| `sorafs` | CAR, manifest builder, fetch, moderation, optional QUIC bridge, CLI, Node and pin workflows |

The [runner](../../scripts/windows_native_consumers.py) retains Cargo output in
`target/platform-consumers`. It checks each filter and required native group
against completed passing tests. A full suite must report zero filtered tests.
Unrecognized ignores, missing tests and failed targets fail the run. Recognized
child probes, benchmarks and release-package cases earn no passes when
ignored. The SoraFS group requires the governance history tests for signed-head
publication, restart, tamper detection and archives of pruned blocks. Kubo results
below come from earlier sources, before its removal. Full service, independent
artifact trust, installed SDKs, four shipping executables and physical crash
recovery require their own evidence.

The Windows package checks run under native Python and Git Bash. The
[release file owner](../../scripts/release_artifact_windows.py) keeps the
NTFS directory chain and the original file open through each read. A new
output has a protected DACL. Only the owner can write. Mode `0600` creates
a private receipt, `0644` adds public read access and `0755` adds public
read and execute access for an `.exe`. Failure cleanup uses the creator
handle. The Windows owner checks actual execute access and rejects unsafe
write grants on the input, its release root and the intervening directories.
SoraFS stages the archive in its destination directory and uses the exclusive
creator handle for writing, extraction, smoke testing, hashing and publication.
If another file appears at the destination first, publication fails and the
packager removes only its own staging file.

## December 2026 component checks

On the clean NTFS checkout of `0b866d2215`, the developer bundle and renewal
preflights each measured 64 GiB of installed RAM and over 640 GiB of free
storage. Both clear the 13 GiB RAM and 50 GiB disk requirements. These
measurements supersede the earlier disk shortage on this host. They do not
establish a complete installed bundle or a successful renewal.

On Windows 11 build 26300 with MSVC Rust 1.99.1 and NTFS fixtures, the
filesystem library passed 311 tests including the eight cross-parent journal
cases, eight strict public-input cases and ten directory mutation cases.
The admitted-read zeroization test passed separately. The Windows owner can
now flush a revalidated regular file and order directory creation from the
leaf through owned ancestors. An ordinary single-link file can be unlinked
while an admitted reader keeps its bytes. The test checks that the name
disappears before the reader closes. Private and multiply linked files keep
their existing disposition rules.

Block-body persistence reproduced Win32 error 206 when a 64-character
digest completed a 274-character local path. The NTFS owner now extends
checked local drive names at the native call boundary, including directory
creation and handle-based rename. It preserves the caller's path and
rejects unnormalized names before applying the extended prefix. A regression
exercises long Unicode ancestors, exclusive create, replacement, bounded
read and reopening the same directory.
The release library passed all 55 tests, including four real symlink checks.
The release CLI passed 39 tests and the process bridge passed eight.
The three CLI child entries and one bridge child entry
ran through their parents and earned no separate passes. Both owners reject
missing and unknown child modes. A separate bootstrap child checks all five
build environment settings without a fixture mode variable. All 22 documentation
tests and strict all-target, all-feature Clippy for the filesystem, release,
bridge and source-delivery owners passed. The configuration library passed
all 72 tests. All 30 journal tests passed.

Using a local fixture DLL and provenance emitter, the seven Windows Python
release suites passed all 122 checks, including both symlink fixtures.
The entry and descendant checks allow separate waits for the Git
source census and the child handshake. The descendant must become ready within
20 seconds of entry. These artifacts were built locally for testing.
Release preparation rejects a rooted cancellation path without a drive
before starting the publisher, including on Python 3.12 where
`os.path.isabs` alone accepts that spelling.

The measurement suite passed 125 checks on Windows and 124 on Linux.
Each run ignored one fixture generator. The Windows checks include real
process CPU time, peak resident memory and explicit unavailability of Unix
metrics. The dependency inventory now matches the seven workspace packages
in the normal and build graph. The private-swap timing harness is test-only.
The Norito codec profiler uses the current thread's user and kernel times
on Windows. Its clock advanced during real codec work. The execution STARK
CPU clock and proof-byte parity controls also passed.

On the Core i7-11800H, both the default and no-default-feature FHE builds
passed 291 library tests, nine canonical vectors, seven clearing tests and
four RNS chain tests. Each ordinary run ignored four explicit diagnostics.
Running the mandatory AVX2 test separately passed on the default build.
The same test on the scalar image failed as required with exit 101 and
`Scalar` in place of `Avx2`. These results establish arithmetic correctness
for the tested cases. Named Xeon timings remain outstanding.

Isolated MSVC builds imported the SHA-256 and DIF modules and used verbatim
sections of their dispatch or arithmetic code. All eight IVM SHA-256 tests
passed. The mandatory SHA-NI run recorded 462 completed blocks. The AVX2
DIF window matched independent modular arithmetic over 282,800 vector blocks
and 2,200 scalar pairs. The full-prefix transform matched the scalar result
over 1,355,630 vector blocks and 955,694 scalar pairs with one and eight
workers. Scalar fallback passed in both builds. Both mandatory AVX2 checks
refused the feature-off build with exit 101.

The actual MSVC IVM library passed seven ordinary SHA-256 tests and the
separately invoked SHA-NI test, which recorded 462 completed blocks.
The grouped IVM target passed all three gas policy tests.
The MSVC `iroha_core_privacy` library passed all five required AVX2 DIF
tests with package optimization level 3. All six registered batch shapes
matched the scalar reference. The feature-off build passed three fallback
tests and correctly refused all five AVX2-only tests with exit 101.
See the [Intel execution record](intel_avx2.md).

The standalone native source-identity tests passed 35 cases, including
junction rejection, exact native spelling and the missing Swift link
regression. The Linux suite passed all 36 cases. The ancestor test builds a
relative target with native separators and checks its resolved identity
before testing the scanner. A literal slash in the Windows target previously
caused error 123 before the scanner could check the parent.

The CAR library passed all 421 tests, including 38 native directory and
Taikai checks and the 513 MiB streaming case. The manual workflow requests
that case explicitly. Fetch and manifest-builder passed 47 and 43 tests.
The orchestrator library with the optional QUIC proxy passed 287 tests and
ignored a routing benchmark. The CLI passed 189 tests and the parity target
passed three. With the help fixes, all 86 orchestrator CLI integration
tests and all 11 fetch CLI integration tests passed. Those tests require
successful help on standard output, rejection of malformed invocations
and continued exclusion of retired proof-stream options. The four Linux
orchestrator targets with the proxy enabled passed 539 tests.
The Windows runs covered 11 model, 17 provenance, nine software signing-key and six
QUIC file-bridge controls. Signed provenance logs must now decode under
the reader's budget before publication. The moderation runner rejects a
network path when it retains and hashes its own executable. These diagnostics
used byte-checked copies of the MSVC test executables on NTFS. For the
moderation suite, set `CARGO_TARGET_DIR` to a private local NTFS directory
under the user profile. An ancestor writable by other users disqualifies
the running image. The 189 cases passed on a SHA-256-identical copy in the
user's temporary directory.

The complete Windows Node library passed 1,647 tests with three intentional
ignores. The writer test invoked the ignored child probe. The other two
tests passed separately with checksum-verified Windows Kubo 0.42.0
for IPNS and signed-head publication, restart and tamper detection.
The separate Kubo checks used the workspace test profile.

The Windows Node library can reopen a checkpoint while another process
creates or removes an unrelated directory under the same parent. NTFS
updates the parent's last-write and change times during those operations.
Comparing those timestamps while walking to the storage root caused
intermittent `WouldBlock` errors. Each intermediate handle now retains
its volume and file identity, directory attributes and creation time
across inspection. Reparse points remain forbidden. The selected root
and its contents retain the full metadata and access checks.

Concurrent initialization of the two-slot store can also change directory
timestamps between samples. On Windows the store takes up to four samples
of the same open directory when metadata inspection returns `WouldBlock`.
It never retries the path lookup, access decision or mutation. The isolated
MSVC module passed 79 cases and the concurrent open/create test passed 128
consecutive runs.

The regression reproduced the original error on all three runs. Both the
sibling-change and indirect-parent tests passed three times after the fix.
All 19 required cases passed on the Cargo-built executable during 26,207
cycles of creating and removing an unrelated sibling and changing the
parent timestamp. This includes both file symlink tests and loading
checkpointed history from the real publisher.

Three provider-ingest tests used a 20 ms lease and relied on Windows
scheduling the renewal every 5 ms. A scheduling delay could expire the
claim before a 250 ms soft timeout. The tests now measure leases, renewal
and storage delays on the same paused Tokio clock. They verify that the
same claim remains live past the soft deadline, that shutdown drains the
write and that missing a full lease still causes expiry. All four checks
passed 40 consecutive runs. Production lease and timeout policies are
unchanged. On Linux, all 86 provider-ingest tests passed. The complete
Node library passed 1,624 tests with the same three intentional ignores.
Both real Kubo checks passed separately on the same Linux executable.

The Node CLI passed 22 tests on Windows and 23 on Linux. On both hosts, 17
pin workflows passed, including the preseed session, ingest and export, and
both proof-of-retrievability flows. The separate SORA CARS release roundtrip
requires its distribution and native package and remained ignored. Windows
checks cover the sparse inventory, junctions in preseed paths, inherited
access on receipt directories and refusal of hard links, alternate streams
and competing writers before truncation. Receipt publication syncs the
original private staging file and installs it without replacement. Recovery
and replay check the exact receipt bytes. The Linux CLI and pin workflows
passed strict Clippy.

The QUIC cancellation test verifies that queued disk work still excludes
writes and directory replacement. A weak reference can expire before the
worker finishes closing its handles. The test now waits for the next job on
the sole blocking worker before checking that the file and directory are
writable again. The original test failed once in 24 repetitions. The revised
test passed 48 consecutive runs with three processes running concurrently.

The Windows CLI runs deployment on an 8 MiB worker stack. The default
1 MiB main stack overflowed during signed genesis verification. All five
deployment cases now pass with verification intact. They use a fresh signed
four-validator checkpoint from `NativeFinalityFixture` independent of the
test server. The retained native-finality capture still matches its recorded
hashes but fails current account-witness decoding. Its regeneration belongs
to [phase 4 of the account cutover](../../specs/account_id_commitment.md#94-landing-order).
The deployment checks do not qualify that capture.

The full telemetry library with `event-exporter` and `dev-telemetry` passed
146 tests on Windows and 145 on Linux. Windows coverage includes 13 native
checkpoint tests. The developer output writer retains an exclusive private
read/write handle so it can truncate a partial record before replay. It
checks the directory and named file against the retained originals before
and after recovery. Tests cover competing writers, replacement, inherited
permissions and restart. The unavailable collector test withholds its
WebSocket handshake during startup and closes the accepted peer to exercise
shutdown. It still requires startup within 100 ms and shutdown within one
second.

In an isolated MSVC build, the Kura path test reproduced a false failure.
Joining dot components to a verbatim path normalized them away before the
reader saw them. The corrected probe preserves the exact path spelling and
passed all five checks. The parent-directory symlink test runs separately.

The finalized reputation and provider archives check local drive spelling
before creation. The retained directory owner opens the drive prefix and
root separator together and revalidates every ancestor. The tests cover
both ordinary and verbatim NTFS paths.

On Windows a mutable geometry journal excludes other writers. Publication
checks the identity, private DACL and bytes of a reader while the original
writer is still open. It releases the writer before releasing the claim.
State keeps the reader and excludes writes and deletion during its final
check. A pending write keeps the original writer across retries. Storage
fixtures snapshot the exact observed length of each file so they can check
the empty, locked Kura file without issuing a read past its end.

When Kura and tiered State share a parent directory, Kura holds it open
against deletion. The tiered backend requests attribute access for that
parent so it can synchronize metadata after changing a child. The parent
handle refuses rename and removal of the parent itself. Lane moves still
require a separately retained original with delete access. During preparation,
the planner rejects a lane move that would displace a configured storage
root, including a directory still awaiting creation below that lane. This
keeps both the forward operation and rollback bound to the original roots.

An earlier MSVC Core run selected 1,387 tests from 17,016. It passed
1,386, including all 117 Kura lane geometry tests, 12 tiered geometry
tests and eight State completion tests. All 52 stream-token gateway,
96 finalized provider, 68 finalized reputation and 15 native archive
filesystem tests passed.
The archive fixtures use private files so malformed records reach the
decoder. Both file and parent-directory symlink rejection checks passed.
The tiered manifest benchmark passed separately on the same executable
with 266,000 initial rows and 20 rounds of 30 changes and three inserts.
The interrupted journal replacement test requires the original I/O error
and the exact journal path. A rollback failure cannot satisfy it.

The recovery selection now covers checkpoint prefixes, original-body pruning,
snapshot publication, signed-history replay and NTFS safety records. An open
reader keeps its original body after pruning while Kura can retire the empty
directory. A checkpoint write refused by the filesystem leaves certified
height unpublished. The reward suite separately exercised 16 process
termination and recovery pairs. These checks do not simulate power loss.
The Sumeragi contract check matched 113 Lean models. The driver refinement
matched 249 rules and 234 reviewed source items.

The expanded Core selection exposed two assumptions left over from embedded
account keys. The committed gas receiver must reserve I105 conversion
scratch before parsing borrowed text. It now returns the original Norito
refusal at zero capacity and one byte below the required budget, and
accepts the exact budget. All 57 gas-policy tests and 21 account-model
checks passed, including JSON and binary round trips.

The authority registry already charges one 50-byte ID per operand. Local
capture allowances and tests now use that same cost for single-key,
multisig and protocol accounts. These estimates affect scheduling only.
All 167 focused checks passed, covering the gas receiver, both current
and prior ownership records, frozen snapshots and their work limits.
This selection overlaps the Core run.

The integrated Windows CLI library passed 316 of 317 selected cases,
including Taikai output and deployment authority symlink rejection.
One crash helper was ignored and ran through its parent.
The selection includes private state-root admission, service discovery
reconstruction from the original archive and all ten refresh tests. The
crash recovery parent invoked the ignored child at the selected durable
steps. The relative-path test requires the child to confirm it reopened the
original journal and verified the retained bytes. A successful process exit
with zero matching tests now fails that check. The CLI authority tests also
exercise hard links, extra names and modified files independently of the
file symlink fixture.

An isolated Windows build of the Torii ISO reader and metadata checks
reproduced the sharing violation with the writer open. All seven checks
passed after the fixture closed its writers. A standalone build of the
TestNetwork port allocator passed 12 tests on Windows and 14 on Linux.
The three Windows process checks passed, including observation of a real
child with exit code 259. Each suite excludes its helper from the pass count
and requires the parent test to exercise it. Direct attempts to run either
helper without its parent fixture failed as required.
The expanded Torii selection passed all 298 tests on `0b866d2215`. This
includes native signer custody, admission, cleanup, recovery after a callback
crash and the requirement for operator signatures. The attachment
tests create private storage using the SoraFS access policy before checking
exact removal with retained handles and refusal of nonempty directories.
The ISO replacement test moves the open child out of its parent before
renaming the parent on Windows. Both sync calls complete before Torii
rejects the replacement. The Makoto reader fixture creates a private seed
with exclusive creation. Its local test verifies private readback and
refusal to overwrite. The external Makoto peer test remains separate.

The complete TestNetwork library passed 419 tests. Three helper entries
remain ignored as standalone tests. The suite covers release admission,
port leases, process lifetime and native peer shutdown. On Windows the
merged peer configuration resolves paths against the peer's base file.
This keeps the synthetic inline origin out of NTFS paths. Each peer has
its own Torii storage directory unless the test sets one explicitly.
The expanded daemon run passed 131 tests including signer symlink
rejection, live-store exclusion, replay and runtime snapshot recovery.
Two child probes ran through their parents. The four portable
Inrou device-resolution tests passed using NTFS junctions and the bounded log
drain test passed. Only the fixture path names change on Windows because
NTFS reserves the colon for streams. The device attributes retain the Linux
`major:minor` syntax. These tests do not run a Linux cgroup on Windows.

On a checkout where other users can modify an ancestor, 51 daemon tests
failed while creating private credentials or receipt stores. The Windows
fixtures now create independent stores under the user's temporary
directory. The production reader still checks the full path and rejects
unsafe permissions. Unix fixtures continue to use the checkout.

Concurrent release builds exposed timeouts in production issuance,
software issue and recovery, and gateway serving. Under lower load the
same daemon test image passed the full selection with the original
deadlines, including the 60-second token lifetime. The telemetry library
passed all 146 tests.

All seven groups passed the consumer runner's required-name and ignore
checks on December 26. The runner used `c8466f0406` with the daemon test
fixes below. Two earlier attempts failed in provider owner rotation and
software token recovery respectively. The complete rerun passed with the
original deadlines. These selections overlap the full workspace tests and
are counted separately.

| Group | Suites | Passed |
| --- | ---: | ---: |
| Core | 1 | 1,418 |
| CLI | 1 | 325 |
| Network | 2 | 134 |
| Services | 3 | 588 |
| SCCP | 2 | 48 |
| SDK | 3 | 79 |
| SoraFS | 11 | 2,949 |
| Total | 23 | 5,541 |

An earlier run verified that all five cases blocked by error 1314 passed
under the ordinary test account with Windows Developer Mode enabled.
The same MSVC test executables ran before and after the setting changed.
Each NTFS copy retained the original SHA-256 digest.

The expanded consumer runner passed all 80 tests on Windows. It accepts
the Rust test harness's expected-panic annotation while still requiring a
passing result for that case. The Linux run under WSL2 passed 70
and skipped the NTFS junction and long-path tests. The preflight rejects a
redirected Swift directory and checks the exact Git object ID without
inheriting an alternate index. The runner rejects a filtered CAR run even
when all 38 required Windows cases are present. A native Git checkout of
the 15 longest tracked paths under a deep NTFS directory reproduced
`Filename too long`. With `core.longpaths=true`, all 15 matched the source bytes.

The Windows network selection now exercises the SoraNet ticket-revocation,
token and replay ledgers. The handshake must open its durable ledger before
accepting peers. Its NTFS owner retains the directory ancestry, exclusive
sidecar and selected private journal. Replacement checks the original journal
and retains both handles after a failed post-rename barrier. Reopening must
preserve consumed tickets and the clock high-water mark. Time fixtures
use a representable subsecond tick on Windows.

On Windows the relay holds a private `.lock` file beside its compliance log
through recovery and rotation. A second writer must fail even while the
active name is vacant. Incentive snapshot writers share a separate private
`.iroha-incentives.lock` in their spool. Only an exclusive holder may
reclaim abandoned incentive stages, identified by the
`.iroha-incentive-snapshot-` prefix and 32 lowercase hexadecimal digits.
Atomic stages belonging to other writers must survive recovery.

Windows can run the Soracloud manager with Inrou hosting disabled and no
local egress state. The manager pins its state directory, refuses residual
egress checkpoints and replaces a previous process's published snapshot.
The Windows fixtures use a private temporary directory and omit the
guest identity when hosting is disabled. Tests that invoke Unix process
tools or use Unix error codes run on Unix. All 253 applicable SoraCloud
runtime tests passed. Linux remains the required host for Inrou execution. Offline
storage and replay checks must refuse the live Kura store. Their fixtures
compare every file's observed extent, including the empty lock whose
byte-range lock prevents a read past EOF on Windows.

Twelve native release-file checks passed, including competing writers,
directory replacement, NTFS junctions, hard links, public write grants,
drive-relative paths and cleanup after a failed directory sync or descriptor
allocation. Command capture waits for final validation of the original and
the private image before publishing output. Git Bash and Windows Python 3.12.10
packaged an MSVC executable fixture twice. Both runs captured the expected
help, advert and bundle output. The archives, manifests and checksums
matched byte for byte, including binary and header contents and tar metadata.
The SoraFS candidate packager passed all 34 checks on Windows using native PE
fixtures, including both symlink cases, deletion during the smoke test and a
write attempt after hashing. All 27 applicable Linux controls passed.
These tests exercise unsigned staging and replay.

The aggregate verifier checks the packager's exact per-platform signer
inventory, including the Windows unsupported-transport notice. On Windows
it reads link counts without following reparse points and uses binary
descriptors to preserve payload and manifest bytes. All 23 native manifest
tests passed. The five-target supply chain check requires three packaged
programs to pass the Windows smoke test and five on each Unix target.
All 47 combined manifest and supply chain tests passed under WSL.

The December 29 x64 MSVC packages use commit
`bac4646150e8d93d9db927c7de160672b644e0d0` on NTFS with LF line endings
and real symlinks, plus the four-file candidate patch with SHA-256
`ffe18851e3b15e0c877e1f52cc520b27b7eaa8aa60b2a6caae2ba68e63055156`.
The patch covers private share publication, independent private copies of
lane archives and the Kaigi close record and its test. Cargo.lock has SHA-256
`7eab97cbefaff4ac87113d51dccc564c1c891c73ced52356467e3277896c2bdf`.
The three CLI builds used separate locked Cargo invocations matching the
[release job](../../.github/workflows/sorafs-cli-release.yml).
Hash-verified copies of `iroha`, `iroha3d`, `kagami`, `sorafs_cli` and
`sorafs_fetch` displayed help. The `iroha3d_taira` launcher returned
its documented exit code 2 because it requires Unix descriptor custody.

The CLI records fixture paths in its validation output. The packager runs
from the workspace root with relative inputs so those records omit the
checkout path. Two packaging runs in each of two NTFS checkouts using
the same compiled programs produced identical
archives, manifests and checksums. Verification covered all five Iroha files and
21 SoraFS payload files, including the embedded Iroha package. All three
SoraFS package executables passed the clean extraction smoke test.

| Unsigned MSVC package | Archive SHA-256 |
| --- | --- |
| Iroha CLI | `4dced3c90868e517656ecca7f3226c0c592bb293325105d7a389ba9e64190cf8` |
| SoraFS CLI | `b4cf58cb59acfbeb1be05a75c2739c9de54fe3009a4f1180eadead51391712cf` |

Every packaged executable matched its build output. The local
`dist/windows-bac46461-qualification/` directory contains the source identity,
candidate patch, build commands, executable inventory and a Python verifier. The authenticated
release still requires independently trusted tools and a signed aggregate
manifest.

The staged SoraFS CLI packed the 44,837,287-byte Iroha archive into a CAR
and built its manifest with an explicit pin retention epoch. Fetch
refused a local provider without an advert.
With implicit provider metadata explicitly enabled for this offline check,
fetch reconstructed the exact archive. Changing one byte in the provider
caused a chunk digest mismatch and left no destination file. The separate
SORA CARS website distribution still needs its own package check.

The Windows release readers check reparse points and retain native
file identity through validation. Version checks covered 13 packages
and automation checks covered three workflows. The combined Windows
selection passed 739 cases and 107 subtests. The 12 skips cover one
Unix FIFO case and 11 physical JavaScript tree checks that require POSIX
directory descriptors. Windows verifies refusal before opening the tree
and checks member bounds independently. The installed JavaScript tree
and parent input suites passed all 156 checks in WSL. All 93 JavaScript qualification
source tests passed under WSL, including the physical checks. The Linux
packager passed 33 cases on the native WSL filesystem.

The Windows stage verified all 31 payload checksums. Syft 1.44.0 and
Grype 0.112.0 with the December 25 database reported no findings in either
the 2,441-package source inventory or the five-package platform inventory.
The source scan warned about the unbuilt Swift bridge link and an
unparseable Swift abseil package URL. The Windows stage supplies no
evidence for other targets.

The updated Windows relay library passed 664 tests with two ignored. Both
private-read integration tests passed. Private fixtures use protected
directories and close writers before admission. The compliance rotation
test attempts a second open while the log name is vacant. The incentive
recovery test checks that unrelated stages survive. The authenticated VPN
transport still requires Unix peer credentials. A separate native bridge
run passed 354 KAGEMUSHA wallet tests with two ignores. The Windows checks
require the sharing violation on attempted replacement of a retained root
and detect replacement of an observed file with identical content.

The Kaigi route tests create protected storage inside a temporary parent.
An inherited Windows DACL had prevented the hub configuration and
revocation fixtures from opening. All 107 library tests passed with this
fixture, including an explicit reopen through `iroha_fs::PrivateDirectory`.

All 57 focused Torii tests passed with the revised fixtures. The reserve
and orderbook tests distinguish an absent finalized tip from an inactive
policy after signed genesis. The deployment snapshot includes its audit
event. Both DA routes refuse unsigned requests before reading the body
and reject a signed request one byte over their respective limits. Hosted
HTTP tests verify retry advice at the public middleware boundary, CORS on
cataloged routes and a single owner of the private settlement sidecar.

Windows replay accounts for all hard links to a reused tiered leaf before
copying its bytes. The names must match the same segment and filename in
distinct published generations under the store's `tiered_state` and
`da_wsv_snapshots` directories. Each destination has its own private file.
The replay tests reject unrelated or changing aliases and retain single-link
checks on journals. The filesystem suite passed 324 Windows unit tests and
20 documentation tests. The Linux library on WSL passed 304 with two ignored.

Kagami generated four distinct configurations for one loopback network.
All passed offline admission. On a 69-code-unit temporary root, the
rebuilt Iroha CLI submitted one signed Log. All four validators reported
that exact transaction applied at height 2 before and after restarting
from their original stores. Offline inspection refused the live Kura
lock on both boots. All eight daemon processes exited cleanly on stdin
closure. All four stopped stores replayed from genesis to the same tip.
An earlier idle restart and replay stayed at height 1.

In a fresh run, one validator stopped cleanly at genesis. The remaining
three committed a signed Log. Inspection confirmed the offline store
still held only genesis. On rejoining with that store, the fourth
validator caught up to the same applied transaction. All five processes
exited cleanly and all four replays agreed. These local checks cover
graceful absence and restart. Physical power loss, remote service
operation and authenticated release admission remain separate gates.

The four-peer profile target passed all 21 tests with the rebuilt launcher
and Kagami. It installs a predealt beacon without restarting the validators
and checks the stopped stores. All four reported the same block hash at
height 65. The Windows child environment supplies the
private temporary directory for offline validation and the native Windows
directory for Winsock. Kagami admits fresh and matching owner-private genesis
identities and rejects explicit identity replacement. The eight focused
key and identity checks passed.

The Windows snapshot writer publishes `current` through a retained
same-directory stage. On NTFS a reader can still read the old pointer after
replacement. The repeated-publication and checkpoint floor cases pass.
On `79d83ab089`, all 460 storage positions match the installed inventory
and its 36 reviewed fresh-genesis changes. All 410 instruction IDs are
present. The 19 changed payload layouts match the
[reviewed successors](../../specs/runtime_successor_instruction_layouts.tsv).
The installed inventories remain pinned. These comparisons grant no
authority to change the meaning of installed data on a running network.

Windows now starts the SCCP keeper with a protected, single-link key.
All 38 keeper tests passed. On clean commit `79d83ab089`, all 22 SCCP
lane tests passed.
The four-validator run observed the mandatory one-hour heartbeat and its
successor, sealed the signed metadata prefix through height 4,097 and
verified the prior-generation forgery penalty at height 4,100.

On the clean daemon, the 12-peer disjoint-committee test stalled after
both lanes applied height 1. All 209 observed builds of global height 4
missed the 200 ms deadline. A private lock observation now checks its
full ancestry before and after the leaf lookup, including on failure.
Every link retains its two fresh ACL reads, with the effective user
resolved once per synchronous walk. Median merge work at height 4 fell
from 72 walks and 720 ancestor opens to 40 walks and 400 opens.
The rebuilt daemon passed the paid merge, stopped-lane isolation, recovery,
all-peer restart and fresh paid work checks. Only one of 83 observed builds
of height 4 finished within 200 ms under concurrent load. The passing run
does not establish sustained throughput.

On `19401ba1a7`, the full MSVC workspace command with the
[release workflow](../../.github/workflows/workspace_release.yml) feature
set exited 101 before any test ran. After correcting the economics fixture
import and the required `Copy` implementations, Core still lacks the
`producer_finance` module root and the execution handler for
`ExecuteEconomicOperationV1`. The native Lean build completed all 1,141
jobs. The catalog covers 474 of 475 instructions. The economics operation
has no entry, five Parliament handlers need model review and the report
is stale. The earlier packages do not qualify this source.

The full `cargo test --locked --workspace --no-fail-fast` run on MSVC
Rust 1.99.1 with `c8466f0406` and test patch `b18da221402c` exited 101.
Cargo started 540 test executables and 134 documentation targets and
reported 19 failed targets. Completed summaries reported 80,102 passes,
141 failures and 1,139 ignores. These counts exclude 13 nested probes
and the CLI executable that aborted without a summary.

Separate checks on the workspace test images passed seven required Intel
instruction tests, including a 462-block SHA-NI receipt, and both isolated
Kubo publication tests. The monitor checks both streams before entering
raw mode. Its follow-up passed 67 tests with one benchmark ignored. Managed
generation and reopening use the same private directory spelling, including
the distinction between ordinary and verbatim Windows drive roots. The
deployment library passed 1,298 tests, including private-root reopening
and the provider-ingest projection checks. Eight tests were ignored.

The native source-delivery helper passed eight tests. The delivery suites
using Windows CPython 3.12.10 passed 305 tests and skipped 22 platform-specific
cases. The process supervision suite passed 122 tests. On NTFS,
opening a newly populated directory for the first time can deliver a pending
last-write notification. For a known path list the keeper retains those
directories before arming the watches. It revalidates the same handles and
keeps both watches active through hashing. A transient change followed by
restoration of the original names and timestamps still invalidates the run.

The installed Python SDK passed all 708 selected cases under Windows
CPython 3.12.10 with the default cp1252 locale. The native wheel exposed
all nine required ABI-34 symbols. The updated client runs Requests in a
suspended child assigned to a Windows Job before execution. Its private
pipes bound the request and response, and expiry discards partial results.
Tests exercise blocked writes, redirected logging, worker cleanup and
staking requests. Six standalone transport checks also passed on Linux.

The installed clients read the text liveness response and request both
text and JSON on the version endpoint. The two Python client suites and
paid-pin selection passed 667 cases. On four loopback peers, 24 installed
Python reads and 12 installed portable JavaScript reads passed. In a
separate extended Python run, 20 wallet cases required POSIX worker
custody and seven guard cases required Unix launch support. These
27 cases remain unqualified on Windows.

Concurrent builds exposed startup timeouts on a partially cached Python
installation. The passing run used a private copy with the standard
library bytecode cache populated. All 1,322 other runtime files and both
wheels matched their earlier hashes. The request deadlines and isolated
worker arguments were unchanged. The native wheel predates the final
node rebuild. Authenticated installation still requires a reviewed clean
source and matching new artifacts.

The native Rust SDK library passed all 62 workflow tests on both Windows
and Linux, including 12 storage tests and 14 engine tests. Two fixture
generators remained ignored. Both Windows private-key tests passed, including
rejection of a second name for the key file. Linux passed four private-key
tests. The Windows run checked all 66 selected names against the MSVC test
binary's inventory.

The complete Windows SCCP RPC library passed 148 tests, including all 18
endpoint checks. The wallet passed 88 tests including discovery hint
symlink rejection. A relative-path child and a fixture generator were
ignored. All 90 names matched the test inventory.
Corrupt hints restarted discovery. A valid hint with a second hard link was
refused until that link was removed. Linux passed 147 RPC and 87 wallet tests,
including the real symlink check, with the same two wallet ignores.

Isolated daemon builds passed five credential tests on Windows and six on
Linux, plus nine portable journal tests and six inventory tests on each host.
The Windows loader rejected a second hard link, inherited access and an
open writer. The signer checks exercise inherited access and competing
writers independently of the mandatory symlink case. The pinned receipt
parent invokes a separate ignored child, verifies exclusion while the receipt is pinned and
reopens the journal after release. A missing journal now fails the child
probe. An inherited child path cannot bypass the parent. The service group
requires the same tests in the daemon library.

All seven JavaScript private-file tests passed in the native `iroha_js_host`
library and an isolated MSVC build. They cover both drive spellings,
long Unicode paths, replacement, directory permissions, hard links and
reparse points. Git Bash with Windows Node
24.24.0 and npm 11.21.3 passed the 11 pack tests and a clean installation
and import of the 297-file portable package. A second offline installation
exposed 653 exports and used portable Ed25519. Publication checks use
fixture native artifacts. A separate
Windows npm pack with a fixture checksum manifest produced 286 files.
An offline Linux install of that archive with scripts disabled matched all
14 lock locations and all 1,210 files, including modes and the hidden lock.

The default `npm run test:sorafs-native` run passed all 55 tests with a
local ABI-34 Windows debug binding and its original source checkout.
Earlier imports timed out reading the checkout during concurrent builds.
After the standalone source reader warmed the filesystem cache, each
isolated host verified the source within the original 60-second limit.
The private-file probe also passed at a 329-character NTFS root, including
Unicode replacement and hard-link rejection. The installed npm package
refused that local binding without its checkout verifier. Authenticated
native package installation remains open.

The [JavaScript source and archive verifier](../../specs/sorafs/javascript_original_archives_v1.md)
now verifies all 13 registry originals and their 923 members. It checks
the positions of the three nested Noble packages and binds the two
publication metadata exceptions to exact registry digests. Native Windows
Python passed all 413 archive, dependency and source checks. The Linux run
included installed-tree checks and passed 528 tests. The separate Windows
qualification-source selection passed 67 checks on NTFS. Linux passed
144 Python source, parent-input and ABI checks and 210 child checks with
Node 24.21.0 and lock-verified TypeScript 7.0.2. The physical
tree and child-process checks have separate platform requirements.

Windows Python passed all 44 native SDK artifact checks. The C# staging
verifier passed 14 tests and 107 subtests with synthetic inputs on Windows.
Linux passed 13 tests and skipped the Windows junction case. Staging uses
binary reads and writes and compares each file timestamp with its own
earlier observation through the path or handle. The C# package harness
passed all 31 checks under Git Bash with a simulated CLI.

A separate native Windows run used an isolated .NET 10.0.403 SDK and
22 verified NuGet packages. The Release solution and both samples built
with warnings treated as errors. All 6,091 reported C# cases passed with a
local ABI-34 bridge and live mode gated. The host check found all 96 required symbols and
all seven privacy exports. Two byte comparisons had failed on a CRLF
checkout. The affected output now uses LF explicitly and the canonical
fixture retains its original Git bytes. With a disposable faucet and
four validators, the C# sample obtained a fee quote with explicit null
attachments and signed locally. It submitted no transaction. All eight
policy and puzzle requests passed. The separate live test stopped at
the VPN HTTPS requirement. The local network offers no VPN service.
The authenticated five-platform native NuGet stage remains open.

Native Git checked out all 34,996 entries of `0915a415a8` on NTFS, including
the Swift link. Python used extended local paths to read files that ordinary
Windows paths reported missing at 261 characters. Read-only Git scans set
`core.longpaths=true` independently of checkout and refuse incomplete listings.
A regression test puts an untracked sibling next to a deep tracked file
and requires rejection even when the repository setting is off. Tests also
exercise a deep merge marker and exclusive creation of a source path list.
The Windows clean-index reader compares directory identity, mode, link
count and timestamps. NTFS reported both zero and 49,152 bytes for the
same unchanged `scripts/formal` directory during a scan. The reader excludes
only the Windows directory size from this comparison. File and symlink
sizes remain checked. With this change, `--release-identity-json` completed
on the clean 35,292-entry NTFS checkout of `0b866d2215`. Its index and
commit tree matched, and its lock digest matched an independent SHA-256
read. This identifies the base checkout only.

On `0915a415a8`, Windows retained all entries through a read of the
longest path (326 characters) and checked its contents against the Git
blob. Windows and Linux produced identical clean source and lockfile digests. The separate PLONK
census agreed across all 31,272 paths on both the clean base and a fresh
NTFS checkout with the Windows repairs. Both the native CLI and the Git
Bash preflight verified the tracked link. The release check rejected
uncommitted changes as required.

The reviewed `TRUSTED_RELEASE_SURFACE_SHA256` matched neither the clean
base nor the working tree. Of the 14,595 release inputs, 3,168 paths
already differed between the seal update in `8740fd9330` and the base
commit `0b866d2215`. Those changes need review before the seal
can be refreshed. The later native preflights cleared the disk requirement.

Local logs are untracked under `dist/windows-1211/`.

## Earlier diagnostic snapshots

These results are working-tree engineering checks on Windows 11 Pro
10.0.26200, an Intel Core i7-11800H, and Rust
`1.93.1-x86_64-pc-windows-msvc`. Native `cargo.exe` reads the checkout through
the WSL UNC share. Earlier builds used NTFS temporary or private executable
RAM targets; the recorded five-library diagnostic build used a verified cache
in persistent WSL storage exposed through the share. CAR executes in a same-boot
RAM target seeded from verified persistent inputs; those originals remain retained.
Runtime fixtures use Windows
NTFS temporary directories. The executables call native Windows APIs; these
are not Linux tests under WSL. The checkout contains concurrent changes, so this record
does not identify an immutable release candidate or attest a signed artifact.

The table records distinct source snapshots. The recorded lower run includes
the retained journal and staged-output owners and passes all 100 required controls,
including all 69 filesystem controls. Six genuine error-1314 failures keep the
combined gate rejected. Corrected source passes all five focused native controls and
all-targets/all-features filesystem/release strict lint. The recorded Linux lower gate passes all 365 controls
with two intentional child entries ignored, all 58 required controls, 22
documentation tests and strict lint. Shipping CAR/CLI executables and the optional QUIC image
require their own production, unit and integration checks.

| Owner | Observed result | Scope |
| --- | --- | --- |
| Corrected `iroha_fs` library | Recorded native compilation passes; all 267 library controls execute: 265 pass, two genuine symlink fixtures fail with error 1314 and none are ignored. All 69 required controls pass. The fresh Linux library passes 275 controls with one intentional child entry ignored; its release library and helper pass 51 and 39 controls respectively, with one intentional helper child entry ignored. The recorded Linux gate also passes all 58 required controls, 22 documentation tests and strict lint. | Recorded source, lock, independent archives and original streams rejoin; the subsequently corrected source builds a fresh filesystem image and passes all five focused controls. The separate all-targets/all-features filesystem/release strict-lint continuation passes. The full Windows gate remains rejected; these lower-owner results do not qualify CAR, Core, CLI or Node consumers. |
| Recorded adopted-source `sorafs_car` library | Native compilation and all 383 library controls pass, with zero failures or ignores. All 47 required controls pass: 15 native sink, five fragment, four HTTP/fixture, 20 directory-planner and three Taikai identity controls. Source, lock, current image, independently verified gzip archive, persistent seed inputs and original streams remain unchanged. | The CAR gate passes for its recorded source, including the final bounded inventory recheck. The preceding 380-test run exposed one namespace-mutation failure and remains rejected. This result does not qualify shipping callers, moderation/provenance runtime, the changed five-library graph, a whole service or a release. |
| Windows consumer source implementations | The implemented source covers Taikai artifact alias identity, bounded moderation-model reads through retained roots/files, provenance-log locking/publication, private council-key reads and ordinary moderation signing-key reads through final custody checks. | All three Taikai native controls pass on the recorded CAR image. The 11 model and 17 provenance native controls remain unexecuted. The moderation signing-key port adds nine native controls and one shared parser control, also unexecuted; its input buffers zeroize and earlier read/parser errors retain priority over final custody errors. Council-key and real pack/deploy/toolkit/manifest-builder regressions also require final-source compilation and native execution. These source additions are separate from the planner source qualified by the recorded CAR pass. |
| `iroha_measurement` | 108 unit tests pass, one fixture-regeneration test is intentionally ignored; five layering and six public-API tests pass. Strict all-targets Clippy passes. | Real thread/process CPU clocks and peak working-set bytes; native failure and unit-conversion controls. Address-space limits, load average and thermal state remain explicitly unavailable on Windows. |
| CLI transaction-load output | Eight tests pass in a small harness including the exact production Windows output module and the real `iroha_fs` owner. | Bounded private publication, exact original bytes, destination collisions, unsafe paths and empty-output rejection. This does not compile or qualify the complete CLI dependency graph. |
| `iroha_fhe` | The ignored required-AVX2 execution gate passes with `simd`; the BGV, canonical and RNS-chain integration vectors pass with SIMD and with defaults disabled (7, 9 and 4 tests each). | The instruction gate requires real AVX2 execution and rejects scalar fallback. It is separate from performance qualification and whole-node determinism. |
| Native source delivery | Eight real Rust helper tests and ten selected native Python custody/reader controls pass. Strict helper Clippy passes. | Original-object preservation, bounded framing and digest checks, interrupted delivery, destination races, exact authored intent/receipt readback and binary readback through the retained Windows sharing fence. Inert wheel fixtures do not qualify an SDK artifact. |
| Python delivery gates | The five maintained suites pass 75 tests and fail five symlink fixtures with Windows error 1314. All seven native shell-wrapper controls pass. | Actual Windows CPython 3.12.10 from the official NuGet distribution, a real virtual environment, pytest 8.4.2 and Git Bash. Isolation and `venv` assertions run without substituting an embedded interpreter. |
| Executable publication | Three native executable-seal controls pass, including compilation and loading of a genuine tiny Rust DLL. A separate Python-driven transaction through the actual helper also loads that DLL after completion. | Creator-only owner read-and-execute sealing admits native loading. Ordinary receipt sealing retains exact read-only access and refuses DLL loading. This is loader and custody evidence, not the Iroha SDK ABI or authenticated installed-package gate. |
| Recovered executable reader | Eight native controls and four opaque-API compile-fail examples pass. | A retained reader holds a genuine compiled executable through process execution and refuses writable access, receipt-only access, shared identities, junctions and ACL drift. It provides no creator or writer conversion; this foundation does not authenticate an installed SDK package. |
| Immutable flat batch and retained moves | Thirteen native batch tests, sixteen retained-move controls, twenty documentation tests and strict lower-crate Clippy pass with unchanged recorded sources. | All five originals survive the directory seal and reader handoff; four compiled PE fixtures execute while their originals remain retained. Actual writer/delete exclusion, hardlinks, interrupted sealing, parent-only ACL drift and preseal ACL change/restoration execute. These are filesystem component checks; the release publisher and integrated resolver remain separate gates. |
| Canonical release bundle | The recorded 55-control native library run passes 51 tests; four genuine symlink fixtures fail with error 1314. The helper passes 38 tests with one intentional child entry ignored. All 15 library and 16 helper required controls pass; root-exit/live-descendant controls retain admission until whole-Job completion. | Actual PE launches, original writer/delete exclusion, canonical inventory/content checks and publication failures execute. All 22 combined filesystem/release documentation tests pass. Corrected source passes all five focused native controls and all-targets/all-features filesystem/release strict lint. The six combined symlink-privilege failures remain failures; integrated consumer and active release-corridor checks remain separate. |
| Native process owner | All 18 selected portable/Windows process controls pass; strict all-targets Clippy passes. | Creation-time Job containment retains original process, thread, Job and stream handles through whole-Job completion. Standard and asynchronous release wrappers share this owner. The integrated consumer refresh and complete runtime checks remain required. |
| Native profile fixtures | Twelve native controls pass against the exact maintained private-file, peer-shutdown and primary-token helpers; seven applicable Linux controls also pass. | Real private fixture/log custody, original child stdin EOF and actual non-elevated token admission execute. The four-validator profile-network test remains unexecuted. |
| Optional original-file readers | All five focused native reader tests pass after the public optional-reader wrapper is added. | Initial absence stays distinct from later original-custody failure; the wrapper retains the same native owner. This does not execute downstream archive or provider suites. |
| Canonical publication source keeper | Eleven native tests pass; four POSIX-only controls are skipped and the genuine symlink control fails with error 1314. The latest copied Linux scanner/keeper suites pass 117 controls with four existing Windows-only skips, including all 12 retained-reader exception cases. The recorded native results retain their earlier source scope; final-source native qualification remains open. | The existing canonical aggregate reads original retained files and link targets. Native identity, metadata/security snapshots, writer exclusion, bounded inventory and permanent namespace/root-security latches remain held through a publisher call. The structured publisher retains this keeper together with the reviewed registry and independently authenticated entry/bridge owners; these component checks do not establish hermetic Cargo provenance or release-host qualification. |
| Source-registry path identity | All 25 native tests pass against the exact maintained integration suite, including the same golden digest as the Linux run. | A before-fix test reproduced the Windows separator refusal. Native filesystem paths now serialize canonically while Git wire-path validation stays strict. The actual UNC checkout still refuses its WSL symlink, as described below. |
| `sorafs_node` | Native `cargo check --locked -p sorafs_node --all-targets` passes for the integrated checkpoint and directory-publication changes, with unchanged recorded source hashes. | The complete library, binary and test targets compile on MSVC. A subsequent moderation-checkpoint migration still needs a refreshed check. Warnings remain; a metadata check does not execute the suite or establish whole-service qualification. |
| `iroha_core` | Native `cargo check --locked -p iroha_core --lib` passes for the integrated source, including the membership-segment Windows port. All recorded source hashes remain unchanged during the command. | Original Windows parent/file authority and positioned membership I/O compile in the complete Core library. The integrated test-target check below also compiles its test feature graph; runtime, restart-root and State-publication requirements remain open. |
| Integrated consumer test compilation | The complete native `--tests` check passes for Core, SCCP wallet/RPC, test-network and CLI after the profile fixture port. Recorded Rust/manifest inputs and a separate 64-file supplement remain unchanged. | Actual test bodies compile on MSVC. This input subset is not a complete Cargo compilation-input closure, and later proof-observation edits require refreshed compilation. Archive/FASTPQ and CLI Journal runtime controls remain pending; the subsequent canonical release producer/consumer implementation requires matching integrated compilation and runtime checks. |
| `iroha_sccp_wallet` | The complete maintained native library passes 74 tests and fails one genuine symlink fixture with error 1314; the ordinary harness ignores the vector regenerator and a child entry explicitly invoked by its passing parent. Recorded inputs remain unchanged. | Submission/completion and marker reads recheck the exact stored operation before and after their action. Changed bytes, unsafe ACLs and added links refuse before creating markers. The local-NTFS relative-path child passes. Whole-node and final integrated qualification remain separate. |
| `iroha_sccp_rpc` | All 146 tests in the maintained native library pass with zero ignored. Recorded sources, manifests, SCCP fixtures and local vendor inputs remain unchanged. | The real native file-backed header, key and request paths execute in the complete library. This recorded input subset does not establish hermetic Cargo provenance, whole-node qualification or the separate wallet runtime. |
| Daemon volume observations | Six actual native tests pass for the lower filesystem owner; five platform-independent cases and strict lower-crate Clippy also pass on Linux. | Native volume GUID/capacity observations and malformed-path rejection replace the daemon's direct unsafe calls. These observations supply no directory or file custody authority. |
| Daemon stdin shutdown | The repeat executes all six tests of the exact maintained module with real logger/futures dependencies. Its persisted before/after receipt reports unchanged recorded inputs and no observation failure. | Real child input, interrupted reads and EOF drive the production shutdown signal. The repaired driver retains the original child through wait errors and captures source additions; its recorded input subset does not establish hermetic Cargo provenance. Whole-peer supervision remains separate. |
| Test-network ports and process liveness | All 17 tests pass using the exact maintained port-lease and process-observation modules with real filesystem dependencies; recorded source hashes remain unchanged. | Genuine cross-process leases, abrupt exit, socket conflicts, ACL/junction/hardlink refusal, environment-independent OS namespace selection and a terminated child with exit code 259 execute on Windows. Whole-peer supervision remains a separate integrated gate. |
| Checkpoint custody | Eleven native tests pass in the exact production durable-forwarder module with real `iroha_fs` and Norito. Its separately ignored child-probe entry executes through a passing subprocess test. | Original private parent/file/lock custody, foreign ACL rejection without repair, hardlinks, namespace pinning, cross-process exclusion, replacement and optimistic content recheck after staging. This is a module runtime check; subsequent filesystem APIs and the complete SoraFS service require their own checks. |
| Moderation checkpoint custody | Nine native tests pass against the exact production checkpoint module and its maintained tests. Recorded source hashes remain unchanged. | Real `iroha_fs` admission, bounded private reads, competing equal-byte publication, exact readback, ACL and junction rejection, original writer/delete exclusion and publication-error classification. The small harness projects four parent error variants; the complete orchestrator still requires its refreshed crate check. |
| `iroha_config_base` | Fifty native library tests pass; the source-symlink fixture fails with error 1314. | Complete native file identity, source replacement and sharing controls execute. The symlink rejection assertion still requires an enabled runner. |
| `iroha_operation_journal` | All 23 native library tests pass. | Original parent admission, exclusive creation, immutable records, lock retention and bounded recovery inventory. One concurrent Unix-only filesystem edit changed the receipt's aggregate source hash; the Windows implementation and journal sources remained unchanged. |
| Recorded five-library build | Core, CLI, TestNetwork, SoraFS and Torii test executables compile together on MSVC. All five original and preserved images, recorded sources, compiler events and logs remain unchanged after reboot. | One unified dependency-feature graph on the earlier source; later filesystem/CAR, fixture and deadline changes require fresh compilation and runtime evidence. This does not qualify five isolated default builds, immutable compilation or a release source census. |
| Recorded Torii and TestNetwork owners | All ten selected Torii checkpoint/file-store controls and all 69 selected TestNetwork owner controls pass on the recorded batch. | The complete actual inventories are checked before selection. These controls do not execute the four-program release corridor or a complete multi-peer network. |
| Recorded Core and CLI owners | Core selection refuses before runtime because an outer Unix-only include omits all 34 required Kura reader controls. The CLI selection runs all 169 controls: 130 pass and 39 fail. | Thirty-seven CLI failures stem from Kura opening a Windows directory with ordinary file flags, one from a billing fixture retaining a writable handle, and one from missing symlink privilege. Reviewed source corrections remain pending integrated compilation and runtime qualification. No failed result is converted into a pass. |
| Recorded complete SoraFS library | The complete 1,555-test inventory executes: 1,308 pass, 244 fail and three intentional integration entries remain ignored. All recorded sources, images and logs remain unchanged. | Failures include 126 direct private-checkpoint fixture refusals, 99 unsupported chunk-sink calls, two genuine symlink-privilege failures, two late deadline results, one competing-handle lock fixture, three directory-cleanup failures and eleven dependent assertions. The integrated native sink, retained-parent sync, fixture and monotonic deadline repairs need fresh compilation and runtime evidence. |
| Real Kubo integration | Both separately invoked Kubo 0.42.0 tests pass on the same recorded SoraFS image: IPNS publication and signed-head publication. | These two results do not waive the 244 library failures or qualify a changed source candidate. |

The HTTP fixture correction remains separate from directory traversal. Windows
`CarBuildPlan::from_directory(_with_profile)` now uses retained read-only local-NTFS
directory and single-link file owners, canonical UTF-8 ordering and the existing
fixed inventory/path/payload bounds. It observes each file while reading and each
directory around traversal; it does not provide an atomic whole-tree snapshot or
repair input permissions. All 20 planner controls pass, including canonical UTF-8 ordering, original-handle
exclusions, unsafe-input refusals, exact public bounds and final bounded
re-enumeration that rejects added, removed, renamed or duplicate names. Actual shipping pack, deploy, manifest-builder, toolkit, Soracloud
discovery/static-site/Inrou and node streaming-directory callers still require
native qualification. Existing native custody refusals remain enforced.

The accepted CAR receipt is
`target/qualification/windows-native/maintained-native-car-ram-r1-inventory-recheck-gzip.json`
(`764df5c3dee14b619e40f0bce78a92dff56aed625cbf643b2d4a1d75e1f8b513`).
It records one newly compiled native image, fresh complete and ignored listings,
and the whole-suite execution. All four original commands exit zero without an
observation error. The independent gzip verifies the exact 23,146,496-byte PE;
these recorded source and byte checks do not establish immutable execution or
hermetic compiler provenance.

The canonical producer and cached/public consumers now share the flat native
release manifest and retained program/process owners. The structured entry requires
independent entry and bridge provenance pins on both Linux and Windows. Its shared
bridge and synchronous Python refusal supervisor retain originals through known
completion; an unresolved ordinary observation keeps the initiating process alive.
Windows completion includes the entire original Job, while Unix observes the root.
The copied TestNetwork crate passed 72 selected Linux runtime controls; the
projected producer passed 111 Python controls on Linux. On the recorded native
projection, the shipping-named shared bridge passes six controls and its explicitly
invoked child fixture; the helper passes 31 controls and its explicitly invoked
child fixture. Both strict Clippy gates pass. The complete native Python suite
has 112 passes, two genuine `ERROR_PRIVILEGE_NOT_HELD` (1314) failures and no
skips. The failed cases require a module file symlink and a repository target
directory symlink; all six one-shot supervision controls and the real descendant
custody cases pass. Recorded sources, bridge and emitter remain unchanged, with
no observation error. The full producer gate remains rejected. Actual maintained
producer checks after adoption and integrated consumer compilation/runtime remain
pending; these component results do not qualify the release inputs.

The recorded filesystem library executes all 267 controls: 265 pass, including
all 69 required controls, and two native reparse fixtures fail with symlink
privilege errors
(`ERROR_PRIVILEGE_NOT_HELD`, 1314):

- `windows::custody_io::tests::reparse_entries_are_classified_without_following_and_never_removed_as_files`
- `windows::private_files::tests::borrowed_reopen_rejects_native_file_and_directory_reparse_points`

Those tests and the four failing release-library symlink controls must run on a
symlink-enabled native runner; none were skipped or relabelled as passing. The
recorded source, lock, preserved images and original streams rejoin without an
observer error. The release helper passes 38 controls with one intentional child
entry ignored; the release library passes 51 controls and fails four genuine
symlink fixtures. All 22 combined documentation tests pass. Corrected source
passes all five focused native controls and all-targets/all-features strict lint;
the six symlink-privilege failures keep the full Windows gate rejected. The
recorded Linux suites pass 275 filesystem, 51 release-library and 39 helper
controls, with one intentional child entry ignored in the filesystem and helper
suites. All 58 required controls, 22 documentation tests and strict lint pass. The integrated run also covers exclusive creator slots
that retain the original file after failure, cross-parent directory moves and
optional retained readers. A native notification fence now rejects inventory
callback mutations even when directory timestamps or final names remain unchanged.
The new native CI preflight checks both file and directory symlink creation.
This run includes creator-to-mover conversion, immediate file-publication
observation, snapshot-bound private removal, reversible private moves, volume queries,
immutable flat batches, exact Cargo-output removal and OS-selected local-data APIs.

The maintained source-snapshot driver separately rejects the actual WSL UNC
checkout with `source symlink changed kind`. Its sole Git-indexed symlink,
`IrohaSwift/NoritoBridge.xcframework`, appears through the share as reparse tag
`0xa000001d`; native `readlink` returns Windows error 1 (`Incorrect function`).
Linux reads its exact target, `../dist/NoritoBridge.xcframework`, and completes
the 23,500-path census. The native diagnostic preserves this refusal and does
not claim an accepted source digest or weaken the symlink policy.

The five Python failures have the same missing-privilege prerequisite: one
source-delivery mutation fixture, three original wheel-fixture harness tests,
and one source-package admission fixture. The shell-owned wheel harness now
executes its unchanged program from a temporary script, so the native Windows
command-line length limit no longer prevents it reaching the symlink fixture.

The complete maintained native Rust SDK library passes all 12 workflow storage
and 14 engine tests, with zero failures or ignored tests. Recorded sources and
the compiled test image remain unchanged. The actual Linux SDK passes the same
26 controls. These are SDK component results; authenticated installed packages
and the final release corridor remain unqualified. Diagnostic logs are retained
under `target/qualification/`, outside tracked source; recorded local source and
binary observations do not establish installed-package or release qualification.
The final focused Python and genuine-DLL helper-transaction receipt is
`delivery-python-loader-final.log`; the complete five-suite result is in
`python-five-suites-final.log`. `token-privileges.log` records the missing token
privilege.

For current commands use the platform workflow above. The earlier Rust
1.93.1 toolchain predates the workspace's current minimum Rust version.

The UNC diagnostic also sets Git's `safe.directory` for the exact provided
checkout through process-local `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_0` and
`GIT_CONFIG_VALUE_0`. It does not change global Git configuration or trust a
wildcard. This permits the real inventory command to run; it does not override
the source-symlink refusal described above.

Run the Python gates with a full Windows Python installation and Git Bash
discoverable through `PATH`, after building the helper:

```powershell
cargo build --locked -p iroha_native_source_delivery --features dev-tools
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$env:IROHA_NATIVE_SOURCE_DELIVERY_TEST_HELPER = (Resolve-Path "$target\debug\iroha_native_source_delivery.exe").Path
python -m pytest -q scripts/tests/python_native_source_delivery_test.py scripts/tests/python_native_delivery_gate_contract_test.py scripts/tests/python_wheel_byte_owner_test.py scripts/tests/python_source_owner_admission_test.py scripts/tests/sorafs_python_native_platform_test.py
```

The SDK build started only after checking at least 4 GiB free on `C:` and uses
disabled debug information and incremental compilation. The host has far less
than the 50 GiB required by the Windows native bundle build. No native bundle,
authenticated installed SDK package, signed release, complete Core service,
crash/power-loss qualification or macOS Intel execution is established here.
The remaining outcomes belong to the existing owners in
[`windows_intel_completion_goals.md`](../../specs/windows_intel_completion_goals.md).

Read-only volume inspection found only `C:` mounted, with available space below
the 4 GiB threshold used for the SDK test attempt. Task-owned inactive
incremental caches, abandoned compiler temporaries and old SDK code-generation
archives were removed when disk pressure rose; active metadata artifacts,
executables and diagnostic receipts were preserved. The other fixed volume is
an unmounted 1 GB partition with approximately 120 MB free, so it is not a build
destination. No global cleanup, storage provisioning or privilege-policy
changes were performed.

After the integrated Core check passed, only its superseded earlier metadata
artifact was removed; the verified current metadata remains available. The
superseded embedded Python installation and downloaded archives were also
removed after checking that no native Python process used them. The full NuGet
interpreter, real virtual environment and original loader probe were retained.
Each cleanup has a hashed task-artifact receipt alongside the native logs.

Three exact-file NTFS compression passes over inactive task-cache artifacts
recovered approximately 841 MiB. Before/after SHA-256, byte length, native identity and
modification time matched for every file. This preserved the cache contents;
those passes did not change directory policy. A subsequent scoped operation set
compression inheritance on 1,976 task-cache directories. All 10,625 existing
files retained identical bytes, identities, attributes, timestamps and security
descriptors; directory changes were limited to the compression flag.

A separate no-dependency Cargo control passes with its source and target under
a private RAM-backed UNC directory. Actual MSVC compilation and linking,
build-script execution, proc-macro DLL loading, a unit test and executable
execution all succeed; the emitted PE files target x86-64. This establishes a
possible diagnostic build location, not SDK installation or release qualification.
After the native compiler queue became idle, all 10,663 files in the task cache
(2,772,022,550 logical bytes) were copied into a private RAM-backed target. Every
copied SHA-256 matched. Once the original NTFS cache was confirmed inactive,
its generated build files were removed; all 323 executable/DLL artifacts and
all PDB files were preserved with matching hashes in the task-owned RAM target.
The full inventory and cleanup receipt remain available. This recovered enough
space for focused diagnostics (approximately 3.08 GB free on `C:`), while native
filesystem fixtures remain on NTFS. It does not satisfy the 50 GiB release-build
storage requirement or authenticate a packaged SDK.
