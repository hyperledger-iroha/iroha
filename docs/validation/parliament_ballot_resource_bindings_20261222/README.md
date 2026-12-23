# Parliament V1 verifier measurements

This run repeats the [optimizations](../parliament_ballot_resource_bindings_20261221/optimized/README.md)
on the subsequent checkout. The lockfile changes affect the mobile payment
crate, the payment library and the native bridge. The system parameter
change adds a borrowed accessor for consensus handshake metadata. The
proof sources, AES provider, ballot widths and logical schedules are
unchanged. The timed receipts bind that manifest and accessor.

The candidate writes complete eight-block AES batches into their output
buffer and copies only the short tail. It transposes eight columns and
eight rows at a time. The degree checks and field additions can inline
across crate boundaries. Marked operands keep their first computed degree
error without recomputing it. Counter order, provider calls, erasure of scratch,
proof bytes and budgets are unchanged. The [source list](runtime.sha256)
covers 176 accounting inputs. This run used
`8d2d8212444dfce14cbb89810d6c8b93f0d9d885` with local changes.
The [receipt](cold.json) identifies the measured build overlay, commands, compiler,
source digests and public fixtures. Source and feature assertions are
unsigned engineering evidence. The post-run accounting adds the source
of the temporary two-limb bond limit and separates simultaneous owners
from cumulative requests. These analysis changes do not affect the worker
binaries. The earlier binding and these analysis changes are distinguished
by the SHA-256 fields in the receipt.

## Repeating the missed calls

The [preceding run](../parliament_ballot_resource_bindings_20261221/inventory/README.md) had 14 deploy misses. The new
runs repeated all 124 distinct proofs, sample indices and retry counts.
The receipt binds the identities and lists the old and new values for
each missed position. Of the 14 positions, 11 met the requested strict
limit on replay. The slowest of those 14 took 392.467 ms.

The [intermediate build](../parliament_ballot_resource_bindings_20261221/optimized/intermediate/cold.json) changed only the AES
buffer handling and transpose. It recovered all 14 calls but had one new
miss at 253.651 ms on a valid three-seat vote in run 2. This build
took 56.928 ms at that same position. The intermediate
observation remains a failure for that build.

The control binary came from the original deploy build. Both programs
ran three times on a shared Apple M1 Ultra with normal OS caches. Each
run measured 248 fresh-input calls in one process, including registration
and both valid and late-invalid votes. Runs occurred in order of control 1,
candidate 1, candidate 2, control 2, control 3, candidate 3. The table uses milliseconds except for the last column.

| Run | Control median | Candidate median | Control max | Candidate max | Misses, control / candidate |
|---|---:|---:|---:|---:|---:|
| 1 | 205.206 | 168.581 | 507.941 | 444.212 | 83 / 57 |
| 2 | 210.280 | 197.100 | 620.671 | 522.017 | 94 / 82 |
| 3 | 210.741 | 146.218 | 561.965 | 402.197 | 89 / 30 |

## Candidate observations

**The combined accelerated timing check failed.**
Every accelerated verification is judged against an exclusive 250 ms
limit. A valid and late-invalid maximum in ms is shown for each input.
The canonical release worker starts a new supervised process for every
call. The standalone release and deploy examples decode fresh inputs
inside a warm process.

| Input | Canonical release | Standalone release | Standalone deploy |
|---|---:|---:|---:|
| Registration | — | 201.907 / 271.611 | 352.329 / 440.020 |
| 3 seats | 154.242 / 409.986 | 482.569 / 327.497 | 450.282 / 522.017 |
| 500 seats | 110.539 / 145.126 | 376.828 / 443.179 | 518.800 / 484.193 |
| 1,000 seats | 301.050 / 391.403 | 400.413 / 400.844 | 434.949 / 444.212 |

| Accelerated sample set | Observations | At or above 250 ms |
|---|---:|---:|
| Canonical verification | 186 | 3 |
| Charged standalone process | 248 | 0 |
| Standalone release | 248 | 51 |
| Standalone deploy | 744 | 169 |

The six canonical fixtures were reverified with their original 28-bit
stamps. The median was 74.218 ms and p95 was 119.615 ms.
The longest supervised interval was 436.899 ms.
The maximum occupied block end was 6,291,456 bytes. The separate
55-control campaign did not isolate verification time. Its longest
accelerated original took 292.014 ms including launch. Portable verification
controls took 911.813 to 1401.799 ms. The 248 standalone
fresh processes took at most 213.373 ms including launch.

## CPU time and elapsed time

The [separate CPU diagnostic](cpu-diagnostic.json) repeated the same
186 launches with the same accelerated binary and fixtures. The parent
sampled `getrusage(RUSAGE_CHILDREN)` immediately around each serial
supervisor call. It checked the input hashes, verdicts and complete worker
reports apart from the duration against the primary run. The primary
measurements above remain unchanged.

Five verification intervals reached 250 ms. The slowest took 415.899 ms.
The whole process for that sample used 86.600 ms of user CPU time and
5.942 ms of system CPU time. Even including setup and teardown, the
reported CPU time leaves 323.357 ms of the verification interval
unaccounted for. Both time measurements have finite resolution. This
diagnostic does not distinguish preemption, waiting and other delays.
Process CPU never exceeded 92.542 ms in this series. The wall-clock
requirement still failed.

## One repetition under lower load

The [load comparison](load-study.json) launched once when both the one-
and five-minute load averages fell to at most 65, close to the earlier
campaign's load. The start condition was fixed before monitoring. Every
launch after that point counted, regardless of changes in load. The same
binaries, fixture inputs, sample positions and retry counts were checked.
The host was still shared.

| Sample set | Count | Maximum ms | At or above 250 ms |
|---|---:|---:|---:|
| Canonical verification | 186 | 125.276 | 0 |
| Standalone release | 248 | 545.191 | 3 |
| Standalone deploy | 744 | 390.599 | 10 |

One of the original 14 missed deploy positions still took 251.004 ms.
This additional series failed its combined wall-clock check. Its
observations are separate from the primary series and the CPU diagnostic.

## Evaluating the allocation and compiled paths

The [memory model](../../../scripts/parliament_ballot_workspace_accounting.py)
charges 20 stages including both frozen bond checks. Under the source
schedule and full quota the backend needs three vacant aligned 2 MiB regions.
Both modes restored the original topology in all 560 choices of three
regions. Two vacant regions failed at the lifted columns with the other
fourteen occupied. When each additional frontend owner fits a 256 KiB bin,
the simultaneous count permits 87 additional live blocks alongside the
17 named ones in a 26 MiB prefix. This condition still requires evidence
for the actual codec, runtime, error and cleanup paths.

The [exception analysis](worker-exceptions.json) adds all listed landing
pads of each reached owner to ordinary control flow. It checks immediate
branch targets against the executable and retains indirect edges as
unresolved. The numbers are static counts. They include paths that may
never run together.

| Image | Landing pads | Additional instructions | Additional functions | Additional native sites |
|---|---:|---:|---:|---:|
| Canonical accelerated | 873 | 5,629 | 48 | 199 |
| Canonical portable | 878 | 5,541 | 47 | 198 |
| Charged accelerated | 276 | 1,730 | 12 | 65 |
| Charged portable | 281 | 1,660 | 11 | 64 |

Each canonical graph exposes two additional calls to `_free`. These
sites require ownership and execution analysis before any native memory
bound can be claimed. The tool makes no assumptions about the contents
of registers on landing.

The [routing audit](worker-routing.json) identified six direct native
allocation sites in each canonical verifier and ten in each charged
verifier. Conditional on activation, flag integrity and fatal calls never
returning, two and six sites respectively require the inactive branch.
Four sites remain in each verifier. A separate analysis excludes entries
to two panic routines and the allocation error handler. Four canonical
sites still remain, two requiring TLS destructor-list registration and two
requiring a wait for initialization. No charged verifier sites remain in
this narrower analysis. Counts describe instruction addresses, with no
claim about call frequency, native storage or unmapped indirect calls.

## Logical inventory after the measurements

The [source delta](model-update.json) binds the later accounting to the
timed source list and analysis scripts. It changes six implementation
inputs and six accounting tools, and adds four codec sources to the
inventory. The resulting 185 unique paths include the tools and
`Cargo.lock`, which is compared [by its resolved packages](#lockfile-identity).
The original timing receipt and its 176-file manifest remain unchanged.

The revised sequence decoder moves owned bytes through a single source
enum. Both roster vectors still plan spans before reserving their
destinations. The shared prefix helpers keep the work guard across both
passes. The instruction prefix borrows the same name. The lifecycle work guard now wraps the
registry dispatch after wire lookup. It still spans header and payload
validation and comparison under the same limits. The derive changes
preserve binary layout. The transaction admission path borrows the same
signed authority and reuses its account lookup. The authority binding,
registration encoding and proof charge do not change. These observations preserve the widths and
pass counts in the logical model. They do not transfer the compiled
measurements to a new executable.

The updated schedule counts AES-256 key setup and outer schema hashing.
The workspace model separates the maximum backing before decimal decode,
before the first policy check and after bond validation. The retained
backend bound is unchanged. Run
`python3 scripts/check_parliament_ballot_resource_accounting.py` for the
combined report. Adding `--require-complete` still fails on outstanding
verifier correspondence and native memory obligations.

The [expansion audit](worker-expansion.json) checks the four retained
images against the updated key counts. It verifies the local branches
and the address and contents of the ARM round-constant table. The
portable path binds each direct call to its helper or stub. The scope
starts after the 32-byte length test and stops before allocation.

| Path | Instructions per key | Instructions for 19,133 keys |
|---|---:|---:|
| ARM AES | 809 | 15,478,597 |
| Portable | 6,042 | 115,601,586 |

In the portable path each expansion also calls native zeroing and copy
once each for 960 bytes. The table counts the two calls and excludes
their stub and native bodies. The key schedule is additional to the
provider encryption and drop counts. Instruction visits assume ordinary
execution and the named provider. The audit does not measure elapsed time.

## Lockfile identity

The model used to pin all of `Cargo.lock`. A merge on 22 December 2026 added
two dependencies to `iroha_adoption_import`, which the ballot crates do not
use, and every check that shares the pin refused. The
[checker](../../../scripts/check_parliament_ballot_resource_accounting.py) now
pins the 91 source and manifest files by content, together with the locked
packages that `iroha_zkp_vole` and `iroha_parliament_ballot_proof` can reach.

At that merge they were 200 of the 1,072 locked packages. Most arrive through
Norito, a development dependency of the proof crate. The lockfile does not
mark such dependencies, so they are included. A changed version, source,
checksum or dependency in any of them fails the check, as does a missing or
ambiguous dependency. Edits elsewhere in the lockfile do not. Cargo features
are set by the manifests and are not part of the lockfile.

The [measured lockfile](Cargo.lock.template) has the digest listed in the
timed source list and resolves the same 200 packages as the current one. The
[accounting test](../../../scripts/tests/check_parliament_ballot_resource_accounting_test.py)
checks this, and checks that the other 91 files are byte for byte those of the
timed build. It also rebuilds the whole-file identity
`ed6e4ba1cef4ff51f98f95a7fb3c5c7928f22e964118758b64c0436ec68b718d`
recorded by the compiled receipts.

The accounting report, the sampler report and the oracle report were
regenerated with their own tools after this change. Only source identities
and one sentence about the pin differ. All counts and bounds are the same.
The two receipts name the receipts they replace, which commit `951c0f04f3`
holds.

The [request](../../../scripts/check_parliament_ballot_request_accounting.py) and
[prover](../../../scripts/parliament_ballot_prover_accounting.py) checks also pin the
checker's bytes. With the earlier checker digest their inventories still gave
the earlier pins, so no other input had changed. Their pins were then updated,
and their results are the same.

## Not measured again

No worker was built or run for the lockfile change. The following records
are unchanged and describe the images built with the measured lockfile, not
a binary built from the current checkout.

- The timings in [cold.json](cold.json), [cpu-diagnostic.json](cpu-diagnostic.json)
  and [load-study.json](load-study.json). The failed 250 ms check stands.
- The heap peaks in [charged-peaks.json](charged-peaks.json).
- The image analyses in [worker-provider.json](worker-provider.json) and
  [worker-expansion.json](worker-expansion.json). They need the four retained
  images, which were not available on the machine that made this change.
  Both name the earlier versions of the accounting checker and the verifier
  schedule. The source delta lists those versions as superseded. The tests
  recompose both sets of totals from the retained observations with the
  current schedule and get the same numbers.
- The image analyses in [worker-tls.json](worker-tls.json),
  [worker-exceptions.json](worker-exceptions.json) and
  [worker-routing.json](worker-routing.json). Their tools did not change.

The provider audit compares the whole lockfile with the build receipt. To
repeat it on the retained images, use a separate clone of this checkout with
`Cargo.lock.template` copied over `Cargo.lock`. New images need a new
measurement campaign.

## Evidence boundary

The [provider](worker-provider.json) and [TLS](worker-tls.json) observations
apply to the compiled ARM64 paths and executable sections described by each
receipt. Neither verifies dispatch on every machine or bounds exceptional
exits, native stack depth and runtime storage.

The [charged comparison](charged-peaks.json) reconciles 120 observations
with the unchanged allocation model. The [sampler](ideal_sampler_accounting/receipt.json)
and [oracle](oracle_log_circuit/receipt.json) source reports retain the
same numerical terms. Both qualification requests still refuse.
The [resource contract](../../../specs/parliament_ballot_resource_contract.md)
describes the operation schedule, conditional proof-phase memory bound
and remaining compiled and native paths.

These runs cannot establish a worst-case deadline or assign a cause to
an individual timing miss. No physical baseline validator or phone
qualification, production approval or independent review follows.
