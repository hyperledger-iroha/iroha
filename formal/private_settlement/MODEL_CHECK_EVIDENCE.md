# Atomic private settlement model-check evidence

This file separates development evidence from release evidence. No row below
is release evidence: the release runner must repeat the complete ordered matrix
from one immutable, clean, signed candidate first.

## Corrected models, 2026-12-06

These rows check the models after three corrections against the
implementation at `d1bcdb440d2bf2ed3acc4d5eba4fab30db5776d9`:

- a sponsor abort is accepted until finalization, including after every Commit
  QC;
- the global terminal outcome no longer releases local staged reservations; a
  separate per-leg reconciliation does, after the outcome is committed, with a
  crash possible in between; and
- each leg stages and collects Prepare votes as soon as it is itself audited
  (`PerLegAuditGating = TRUE`), except in the 255-leg count and three-leg
  indexed configurations, which keep the whole-bundle audit barrier.

The checks also cover a durable abort record, sponsor-wallet release after a
committed abort or expiry, and six new negative controls. The models were run
as uncommitted working-tree bytes on top of that revision:

- `AtomicPrivateSettlementV1.tla` SHA-256
  `71e84658feca7603597db8e4623adf743ceec5178f21876c11c4dc0bc823f628`.
- `AtomicPrivateSettlementV1CommitteeFaults.tla` SHA-256
  `00e7b715ca81c8b1aee060aa8030ff99fd2f2b342f6222d1f0c84fbc80c1b57d`.
- TLA+ tools 1.7.4: TLC2 2.19 (rev 5a47802) and SANY2 2.1, pinned JAR SHA-256
  `936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88`. SANY
  accepted both modules with exit status 0.
- Java: Homebrew OpenJDK 21.0.13.1.
- Every TLC run used `-workers 4 -fp 0 -seed 20260829`, `-Xmx4g` and the
  parallel collector, at `nice` 15.
- Host: a shared Apple M3 Max with 16 cores. Load was uncontrolled; the
  one-minute load average recorded before and after these runs was 489 to
  763.

Every passing row below exited `0`, printed TLC's success marker, left zero
queued states, and wrote an empty stderr. Wall times are TLC's own
`Finished in` values under that load.

| Configuration | Ordering | Generated | Distinct | Depth | TLC time | Result |
| --- | --- | ---: | ---: | ---: | --- | --- |
| `AtomicPrivateSettlementV1_3` | per leg | 297 | 142 | 25 | 2 s | pass |
| `AtomicPrivateSettlementV1_expiry` | per leg | 4,705 | 1,630 | 26 | 3 s | pass |
| `AtomicPrivateSettlementV1_255` | barrier | 236,661 | 102,523 | 1,537 | 15 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_2_validator_focused` | per leg | 6,324 | 1,734 | 26 | 6 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_4_clean` | per leg | 8,662 | 2,549 | 44 | 6 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_expiry` | per leg | 25,768 | 8,093 | 35 | 14 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_2` | per leg | 732,483 | 120,215 | 30 | 2 min 24 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_terminal_recovery` | per leg | 943,963 | 158,779 | 41 | 5 min 33 s | pass |
| `AtomicPrivateSettlementV1CommitteeFaults_3` | barrier | 108,777,608 | 11,827,554 | 42 | 4 h 12 min | pass |

`AtomicPrivateSettlementV1CommitteeFaults_2` was also run with the barrier
ordering from the same module bytes: 456,711 states generated, 75,413
distinct, depth 30, pass.

Each of the eleven negative controls stopped with the TLC status and error
shown. A second checker parsed each printed counterexample. It re-evaluated
every `Safety` conjunct on every trace state; for an action property it also
re-evaluated the step predicate on every transition. In every control, only the
targeted conjunct fails, and only on the last state or transition. The state
counts of a violated run cover only what TLC explored before it stopped.

| Configuration | Status | Error | Failing conjunct | Last action |
| --- | ---: | --- | --- | --- |
| `AtomicPrivateSettlementV1_release_wallet_before_terminal_bug` | 12 | Invariant `Safety` | `APSWalletReleaseOnlyAfterTerminalFailure` | `ReleaseWallet` |
| `AtomicPrivateSettlementV1_release_stage_before_terminal_bug` | 13 | Action property `APSStagedReleaseOnlyAfterTerminal` | `StagedReleaseStep` | `ReconcileLocalStage` |
| `AtomicPrivateSettlementV1_apply_after_abort_bug` | 12 | Invariant `Safety` | `APSSingleTerminalOutcome` | `ApplyGlobalTransaction` |
| `AtomicPrivateSettlementV1_commit_before_prepare_bug` | 12 | Invariant `Safety` | `APSAllPrepareBarrier` | `CertifyOneCommit` |
| `AtomicPrivateSettlementV1_drop_stage_on_crash_bug` | 12 | Invariant `Safety` | `APSFsyncBeforePrepare` | `Crash` |
| `AtomicPrivateSettlementV1_partial_apply_bug` | 12 | Invariant `Safety` | `APSAtomicVisibility`, `APSReceiptMatchesAtomicState` | `ApplyGlobalTransaction` |
| `AtomicPrivateSettlementV1CommitteeFaults_release_wallet_without_terminal_bug` | 12 | Invariant `Safety` | `APSWalletReleaseOnlyAfterTerminalFailure` | `ReleaseWallet` |
| `AtomicPrivateSettlementV1CommitteeFaults_release_stage_without_terminal_bug` | 13 | Action property `APSStagedReleaseOnlyAfterTerminal` | `StagedReleaseStep` | `ReconcileLocalStage` |
| `AtomicPrivateSettlementV1CommitteeFaults_apply_after_abort_bug` | 12 | Invariant `Safety` | `APSSingleTerminalOutcome` | `ApplyGlobalStateTransaction` |
| `AtomicPrivateSettlementV1CommitteeFaults_drop_stage_bug` | 13 | Action property `APSDurabilityTemporal` | `DurableStep` staged clause | `CrashCommitteeAt` |
| `AtomicPrivateSettlementV1CommitteeFaults_commit_without_registration_bug` | 12 | Invariant `Safety` | `APSPrepareRegistrationAndCommitBinding` | `CertifyCommitQc` |

Both apply-after-abort traces abort from `CommitCertified` after the carrier
is durable. In the partial-apply control, the receipt conjunct fails because
the receipt of a partially applied bundle claims a complete application.

The machine-local run directory is
`~/dev/iroha-bck26-run-20261206/formal/f1-runs/final/`. It holds the frozen
inputs and their SHA-256 list, the SANY logs, and for every configuration the
TLC stdout and stderr, exit status, command, recorded process priority, and
`uptime` before and after. It also holds the configuration schedule with each
expected outcome, a declaration log that says when and from what that schedule
was transcribed (after the outcomes of 19 configurations were known), and a
per-configuration outcome record. This path is a reproducibility note, not a
DOI artifact.

## Superseded runs

Everything below predates the Prepare-registration refinement and the 2026-12-06
corrections. It is historical development evidence only.

Local evidence captured on 2026-08-29 against repository base commit
`1bdec3b88c348a84776241839fb0e8ad71738b3e` with uncommitted implementation
changes present.

- TLC: TLA+ tools 1.7.4 / TLC 2.19, pinned JAR SHA-256
  `936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88`.
- Java: Homebrew OpenJDK 21.0.12.1 on macOS arm64.
- Model SHA-256 at the run:
  `a7c7f3670052e59e29c9390acdae79cd9babeab04698c4bbf9295a98cf27b667`.
- Runner: `scripts/formal/run_atomic_private_settlement_tlc.sh`.

The then-current count-model bytes and six configurations were repeated on
2026-09-01 with four workers through the current result contract. All three
positive rows reproduced the table below with status 0 and empty stderr; all
three mutations reproduced the required invariant status 12. Frozen-input
development logs are retained under
`/tmp/aps-tlc-count-rest.JIotsT/evidence`. As with the indexed rows, this is a
mutable-checkout partial run and not a complete release report.

Positive results:

| Configuration | Generated | Distinct | Depth | Result |
| --- | ---: | ---: | ---: | --- |
| 3 legs, one crash, bounded liveness | 93 | 64 | 21 | pass |
| 255 legs, one crash, bounded liveness | 199,425 | 100,990 | 1,281 | pass |
| 3 legs, invalid/expiry terminals | 233 | 134 | 21 | pass |

All three negative controls failed with `Invariant Safety is violated`, as
required:

- partial global application;
- Commit before the complete Prepare barrier; and
- loss of a durably staged leg across crash.

This count-symmetry abstraction covers the cross-leg barriers, atomic
visibility, idempotency, expiry, crash recovery, and bounded liveness under
3-of-4 committee availability. It does not prove the STARK relation,
cryptographic implementations, network transport, canonical ordering code, or
storage implementation. Those remain separate test and independent-audit
obligations.

## Superseded committee-indexed refinement run

The historical committee-indexed module SHA-256 at that run was
`acb9dab11739fd2d5f8f2aaa49aad65bbcdda1124a4984a0161db625c38b68f6`.
It was checked with TLA+ tools 1.7.4 / TLC 2.19, pinned JAR SHA-256
`936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88`,
Homebrew OpenJDK 21.0.12.1, four workers, fingerprint index `0`, and seed
`20260829`. SANY accepted both formal modules. Every passing row exited `0`,
left zero queued states, emitted empty stderr, and ended with the exact TLC
success marker.

| Configuration | Generated | Distinct | Depth | Result |
| --- | ---: | ---: | ---: | --- |
| 2 legs, validator faults only | 4,027 | 1,136 | 23 | pass |
| 2 legs, per-committee validator/auditor/channel faults plus committee/global crash | 329,407 | 58,085 | 27 | pass |
| 3 legs, paper-primary full fault and crash mix | 75,562,941 | 8,898,534 | 39 | pass |
| 4 legs, clean indexed path | 1,762 | 598 | 39 | pass |
| 3 legs, abort/expiry and replay rejection | 1,082 | 488 | 31 | pass |
| 2 legs, deliberate staged-record loss on committee crash | 39 | 28 | 10 | required action-property violation, status 13 |

The N=3 run completed in 15 minutes 36 seconds. Its retained development
evidence is `/tmp/aps-tlc-vote-gc-n3.Jymyk7/evidence`; the other current indexed
rows are retained under `/tmp/aps-tlc-indexed-rest.sd6XLd/evidence`. Those
directories contain frozen module/configuration inputs, SANY output, separate
TLC stdout/stderr, statuses, Java version output, and the frozen evidence
tooling. Temporary TLC state queues were removed automatically after success.
These machine-local paths are reproducibility notes, not DOI artifacts.

Those passing liveness configurations checked `Safety`, transition-level
`APSDurabilityTemporal`, transition-level
`APSCertificateQuorumTemporal`, and their terminal liveness property. Vote
collections remain exact committee-member sets until a certificate is created.
The certificate transition checks the pre-state 3-of-4 quorum, then discards
the no-longer-observable vote history; the durable QC remains an opaque marker,
not a signer bitmap. This argument assumes traces begin at the empty `Init`.
A future recovered-state initializer must carry its own QC provenance witness.

Validator identities are exchangeable in this model, so the sole possible
faulty member is represented by validator 1. Once a leg has its Commit QC, its
local volatile fault history is future-inert and is canonicalized. Channel
faults are introduced at the first phase where they can affect delivery; the
model has no wall clock, so an earlier injection is trace-equivalent. Concrete
Hold, Drop, and Delay timing remains a real-process obligation.

Expiry is an adversarial nondeterministic transition representing the point at
which the chain crosses the configured expiry height. The indexed model proves
terminal byte-silence and replay behavior, not the passage or latency of block
height itself. Crash-boundary labels likewise enable a crash once a boundary
has been reached; exact process cuts and persistence acknowledgements remain
real-network evidence obligations. Durability is stronger than a crash-only
check because it is asserted across every modeled transition.

The historical staged-loss mutation configuration exited `13` with exactly
`Error: Action property APSDurabilityTemporal is violated.` and its behavior
trace. Invariant negative controls remain a distinct status-`12` contract. The
formal report producer, runner, shell result contract, and DOI verifier all
enforce that distinction.

The earlier bundle-global-fault, pre-canonicalization, and tabled indexed runs
are superseded. In particular, the table does not qualify the replicated
Prepare-registration lifecycle or its new negative control. Even a new passing
formal run would prove only the bounded abstract state machine, not
cryptographic soundness, transport/storage implementations, real-time latency,
or release readiness. A clean signed candidate, complete ordered formal matrix,
independent review, and DOI-backed archive remain mandatory.
