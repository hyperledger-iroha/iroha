# Signed RS16 daemon recovery on Apple M4 Max

## Frozen source and proof

The release build used a read-only source snapshot from the working tree based on
`89227f74182d469837296ccf2ff4a7c2b44abbef`, including local changes.
The native source inventory contains 32,966 files. A second inventory adds
the completed proofs and their checks. Every Rust source, Cargo manifest and
the lockfile has the same digest in both inventories. The [frozen qualification
record](frozen_qualification.json) identifies the inventories, binaries and
selected proof inputs by SHA-256.

Lean's kernel checked signed availability and the full Sumeragi model.
`Backend.certifiedRepair` connects an honest signer's retained custody to the
encoded rows it can send and the bytes a receiver issues. Each receiver may
lose different rows, up to the parity count in each stripe. The theorem assumes
the holder can reopen the certified bytes, the remaining rows reach the
receiver and its worker gets service. [Theorems and assumptions](../../../formal/lean/README.md#signed-rs16-payload-availability-darbc)

On this snapshot, the real observer admitted rows 0, 1 and 2 and stayed below
threshold for 2.344 s. Releasing parity row 4 led to application of the original
paid registration in 327.372 ms. All four validators agreed on the block and
result. In a separate network the observer recovered eight successive 17,925-byte
payloads. Nearest-rank p95 was 406.404 ms. Peak sampled daemon RSS was
3,946,676,224 bytes and the longest sampling gap was 259 ms.

The [last-row excerpt](frozen_last_row.txt) and [eight-repair excerpt](frozen_eight_repairs.txt)
retain the certified expectations, held-prefix byte cutoffs and observer log
lines. Lean checked all nine acquisitions on the frozen snapshot. The excerpts
omit the libtest terminals required for a fresh replay. For a new daemon run,
pass the complete single-test `--show-output` log to
`python3 -B scripts/formal/sumeragi_daemon_replay.py --transcript <path>`.
Running the script without arguments replays the separate
[release-profile measurements](optimized_measurement.json).

The first frozen cold-voter sweep passed at 4, 7, 10, 13 and 16 validators.
At 19, 22 and 25, surviving peers logged verified height-2 payloads. Their
persisted safety records contained signed Prepare votes at shutdown, with no
retained height-2 lock. At 28 and 31, the logs contain no height-2 custody
and the records contain no signed height-2 Prepare. In each failed run the
transaction was still queued at the 180-second deadline. The voter restart
phase requires prior finality and did not start in these attempts.

## Last-row recovery and workload measurements

Four validators certified a paid account registration at height 3. The observer
had applied height 2 and restarted from that State after the validators stopped.
Its only row source sent the original certificate, signed table and systematic
rows 0, 1 and 2 of a 4+2 stripe. During the hold, the observer recorded three
distinct admissions, and an observer-local query confirmed the account was absent.
On the corrected release-profile daemon, the observer log shows 2.292 s between
the third admission and the single parity row 4. From sending that row to observing
application of the original certified result took 178.804 ms. Row 3 stayed at
the source. The PID and acquisition were identical across the hold and release.
All six daemon runs exited successfully. An earlier development build recovered
the same workload in 385.729 ms.

In a separate test, an established observer transport stayed open with its
encrypted traffic held for 2.658 s. Once traffic resumed, the same observer
acquired four signed rows, verified custody and applied the 1,492-byte paid
block. All five daemon processes exited successfully.

The workload test then used a separate four-validator network and one observer.
The validators certified eight successive paid registrations, each with 16 KiB of
metadata and a 17,925-byte signed payload. The observer recovered all eight on
one process, with one acquisition per block. The limits set before measurement
were a nearest-rank p95 of at most 10 s and a sampled peak RSS of at most 8 GiB
per daemon. For eight observations, nearest-rank p95 is the slowest observation.

| Daemon profile | RSS sampler | Recovered | p95 release to observed application | Largest sampled daemon RSS | Longest sampling interval |
| --- | --- | ---: | ---: | ---: | ---: |
| Corrected release | Darwin `libproc` | 8/8 | 2,558.179 ms | 3,790,733,312 bytes | 260 ms |
| Development | Darwin `ps` | 8/8 | 428.978 ms | 3,858,497,536 bytes | 359 ms |
| Development | Darwin `libproc` | 8/8 | 406.726 ms | 4,533,583,872 bytes | 263 ms |

The maximum permitted sampling gap was one second. Two earlier diagnostic trials
using different daemon binaries exceeded that gap during certification. They
failed the measurement. RSS describes the sampled phase boundaries and intervals.
The latency clock includes transport, reconstruction, application and status polling.
The final sampler reads the OS process start time and resident byte count together.
It records each PID on an absolute 250 ms clock and emits its samples after the
measured phase. The two development measurements used the same daemon and CLI.

The 16-core Apple M4 Max had 128 GiB of RAM and was shared with other builds.
The host reported 16 for both `hw.physicalcpu` and `hw.logicalcpu` and
137438953472 bytes for `hw.memsize` through `sysctl`.
The corrected daemon and CLI used Cargo's `release` profile, Rust 1.99.1 and
Apple's system linker. The harness used the `test` profile. The source hashes
of both queue guards and Core's acceptance check stayed unchanged during the
build. Other files changed in the shared checkout. The measurements identify
the executed binaries by SHA-256.
[Release-profile measurements](optimized_measurement.json) ·
[Development measurements](measurement.json) ·
[Voter-loss and restart receipts](committees.json) ·
[Exact test commands](../../../integration_tests/README.md#signed-rs16-data-availability) ·
[Lean theorems and assumptions](../../../formal/lean/README.md#signed-rs16-payload-availability-darbc)

All peers ran on the same host. These measurements establish local recovery
for the recorded workloads and include the receiver's status polling delay.
Deployment latency and availability of retained rows across sites depend on
the deployment's storage, peer connectivity, bandwidth and worker scheduling.

## Cold voter loss

In each committee of `n = 3f + 1`, the test stops `f` voters after genesis
and before constructing the paid transaction. The remaining `n − f` must
certify and apply it within 180 seconds. Each returning voter must obtain
signed rows, verify the original certified result and show the new account
in its own State. The test checks the committee and signer identities as
well as their counts.

The corrected release-profile daemon passed every supported size from 4 to 31
in steps of three with the original connection settings and deadlines. The
ten certificates had exactly 120 surviving signers in total. All 55 restarted
voters recovered four signed rows and the original account State. All 230
process runs exited successfully. The logs contain 255 network custody
completions across all height-2 proposals, each with a distinct process and
payload source.

For the two largest committees, the survivor time below includes submission,
application by every survivor, original certificate verification and each
survivor's row evidence. Total time also includes network startup, voter
restarts, State checks and teardown.

| Validators | Surviving signers | Restarted voters | Survivor time | Whole run | Clean process exits |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 28 | 19 | 9 | 120.384 s | 347.24 s | 37 |
| 31 | 21 | 10 | 157.857 s | 450.72 s | 41 |

The development build passed at 4, 7, 10, 13, 16, 19, 22 and 25 validators.
At 28, all 19 survivors applied, but the evidence check exceeded its deadline
before restart. Replaying the logs also found a voter that verified custody
twice for the same source and applied the transaction once. The scheduler now
retires queued acquisitions for the completed source, and the driver coalesces
new requests while Core can accept the pending completion. Once that completion
has been consumed, a later request can start a fresh acquisition.

At 31, the transaction remained queued through the 180-second deadline. No
survivor applied it and the ten stopped voters did not enter the restart
phase. These two failed development runs are retained in the
[committee receipts](committees.json).
