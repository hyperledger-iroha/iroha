# Atomic private settlement formal model

The formal package has two complementary models.

`AtomicPrivateSettlementV1.tla` is the count-symmetry model for the production
phase barriers and durability edges. It is parametric over the protocol's
`2..255` participant bound without enumerating interchangeable leg subsets; the
configurations check 3 and 255 legs. It checks that:

- every sidecar is certified by an exact 3-of-4 committee;
- each leg is audited after its own certified sidecar, staged after its own
  audit, and Prepare-certified after its own durable staging;
- the complete ordered Prepare barrier is registered as one exact replicated
  global-state lock before Commit starts; quorum-equivalent 3-of-4 signer
  encodings certify the same logical body and do not fork that identity;
- every Commit QC binds the exact registered identity even after finalization,
  abort, or expiry releases the live registration;
- global application changes either every leg or no leg;
- the sponsor may abort at any point before finalization, including after
  every Commit QC, and an abort record or a passed expiry height excludes any
  application or receipt;
- abort and expiry are byte-silent for private state;
- replay cannot apply a finalized bundle twice;
- the global terminal outcome does not release local staged reservations: a
  separate reconciliation step releases them only after the outcome is
  committed and only while the participant process is online, a crash may fall
  between the two, and once the outcome is committed no step changes it,
  whatever reservations remain;
- the sponsor wallet releases its reserved inputs only after a committed abort
  or expiry; and
- one crash/restart does not discard certified sidecars, staged deltas, the
  Prepare registration, QCs, the carrier, or the receipt.

`AtomicPrivateSettlementV1CommitteeFaults.tla` is the bounded, committee-indexed
refinement. It does not reduce legs to counts. Instead, it explicitly retains:

- the canonical ordinal and abstract unique route for every one of `2..255`
  ordered legs;
- one independent four-validator committee per leg, a stable `f = 1` fault
  identity represented by one exchangeable canonical validator, exact DA,
  Prepare, and Commit signer sets before certification, and opaque durable QC
  markers whose creation is checked against a 3-of-4 pre-state quorum;
- unavailable and Byzantine/equivocating validators, including the proof that
  one equivocator cannot certify a conflicting digest;
- one independently available local auditor per leg;
- authenticated DA, Prepare, and Commit channel faults using the common
  delivery-blocking abstraction to which concrete Hold, Drop, and Delay
  controller behavior refines, with retransmission after healing;
- a coordinator and an explicit 3-of-4 global quorum;
- an exact Prepare-registration record replicated to all four global
  validators, plus a durable identity binding retained by every Commit QC;
- committee, coordinator, and global crash/restart once the sidecar fsync,
  staged-delta fsync, Prepare QC, Prepare registration, Commit QC, Kura append,
  WSV application, receipt-publication, or committed-terminal-outcome boundary
  has been reached, including a committee crash after the global outcome and
  before its local reconciliation;
- a sponsor abort accepted until finalization, including after every Commit
  QC, with a durable abort record that excludes application;
- per-leg reconciliation of local staged reservations after the committed
  terminal outcome, and sponsor-wallet release after a committed abort or
  expiry; and
- transition-level durable-state monotonicity, atomic visibility, at-most-once
  application, a single immutable terminal outcome, expiry lock release,
  replay rejection, and bounded liveness under eventual recovery, including
  eventual release of every local staged reservation and of the wallet
  reservation.

Both models have a `PerLegAuditGating` constant. With `TRUE` a leg stages and
collects Prepare votes as soon as that leg is audited, as validators do
(`committee.rs` and `sidecar_store.rs` check only the leg's own lifecycle),
while other legs may still be collecting. With `FALSE` every leg waits until
the whole bundle is audited, as the in-process test coordinator does
(`crates/iroha_core/src/private_settlement/coordinator.rs`). The barrier
ordering is a subset of the per-leg behaviours. It is used only where the
per-leg state space is too large to enumerate on the evaluation host
(`AtomicPrivateSettlementV1_255.cfg` and
`AtomicPrivateSettlementV1CommitteeFaults_3.cfg`); every other configuration
uses the per-leg ordering. The early Prepare-stage steps of one leg read and
write only that leg's state, and every global step requires every leg's Prepare
QC and therefore a completely audited bundle. Moving each early step after the
last audit therefore turns any per-leg execution that reaches the audited phase
into a barrier-ordered execution with the same state. An execution that aborts
or expires before every leg is audited never reaches a global step, and its
leg-local checks have the same per-leg guards in both orderings. Liveness is
not covered by this argument; it is checked directly in the per-leg
configurations.

The possible faulty validator identity is stable within each committee. Since
validator labels are exchangeable and the model retains exact vote sets,
validator 1 is the canonical representative for that identity. Concrete Hold,
Drop, and Delay modes refine to one common abstract state because the formal
model gives each the same delivery-blocking behavior until healing. The
abstraction does not prove kind-specific delay delivery, drop retry timing, or
hold-release behavior; those modes remain distinct in the real-process matrix.
These are explicit specification abstractions, not TLC
`SYMMETRY` or `VIEW` reductions, so the liveness check does not depend on the
pinned tool's unsafe liveness-under-symmetry path. This matches the stated
static `f = 1` assumption and prevents a mobile adversary from accumulating old
signatures from several identities. Validator, auditor, and authenticated-
channel fault budgets are separate finite counters for every leg. A per-leg
budget of one therefore permits one unavailable or Byzantine validator, one
auditor outage, and one DA/Prepare/Commit channel impairment in every committee
in the same execution. The channel budget is shared by the three channels of
that leg. Crash budgets remain separate bounded scalars.

Fault injection is canonicalized to the first clock-free phase where the fault
can affect voting or delivery. Injecting it earlier produces the same visible
trace because the formal model has no deadlines or wall-clock observations;
the real-process matrix supplies timing-specific evidence. After a leg's
Commit QC, its local volatile fault history is future-inert and is reset to one
canonical representation.

`FairSpec` applies aggregate weak fairness to protocol and recovery steps. This
is sufficient here because every injected fault or crash consumes a finite
budget, every recovery changes state, and protocol progress is monotonic across
a finite phase graph. If the model later gains an unbounded retry/recovery
cycle, the affected leg or channel action must receive per-instance fairness.

Durability is checked as `[][DurableStep]_vars` over every transition rather
than by retaining crash-history copies in each state. Sidecars, Prepare and
Commit QCs, each Commit-to-bundle binding, the complete-bundle digest, carrier,
applied legs, replay marker, application count, receipt, abort record, and
wallet release are monotonic. The live replicated Prepare registration
persists through crash/restart and is cleared only by the finalization, abort,
or expiry transition. Staged deltas persist through crash/restart and through
that terminal transition; they shrink only from a state in which a terminal
outcome is already committed. `APSStagedReleaseOnlyAfterTerminal` additionally
requires the releasing committee (or, in the count model, process) to be
online before and after the step, so a crash never releases a reservation, and
`APSTerminalOutcomeIsFinal` checks that no certificate, registration, carrier,
application, or abort changes once the outcome is committed. This is the
implementation's order: the global transaction removes only the replicated
lock rows, and each local store releases its staged reservation after it has
persisted the authenticated receipt, abort marker, or authoritative expiry
(`reconcile_terminal_state` in `crates/iroha_core/src/private_settlement/sidecar_store.rs`).
The separate `APSPrepareRegistrationCrashRecoveryTemporal` property checks
exact registration preservation whenever a committee, coordinator, or global
processor crosses an offline/online boundary.

The models assume that a restarted process recovers every durable record it
wrote. The durable participant inventory makes the implementation enforce that
assumption: a node whose nonterminal sidecar record is missing at restart fails
closed instead of rejoining without it. In model terms such a node simply stays
offline, which can cost liveness but not safety. The sponsor wallet release
modelled by `ReleaseWallet` is the SDK abort and expiry close-out, which
releases wallet reservations only after an authenticated abort or expiry
outcome. TODO: both behaviours were being implemented in separate changes when
these models were corrected; recheck this paragraph against their merged code.

The indexed registration function is the authoritative committed WSV image at
each global-validator replica. `RegisterCompletePrepareBundle` abstracts the
registration carrier's global consensus and atomic state application into one
transition after a 3-of-4 global quorum is available. An offline process is
therefore modeled as recovering that same committed image on restart; the
model does not claim simultaneous physical disk writes or prove catch-up
transport timing.

Exact signer sets are garbage-collected when their certificate is created so
irrelevant history does not multiply later states. The separate
`APSCertificateQuorumTemporal` action property proves that each new sidecar,
Prepare QC, and Commit QC had an authenticated pre-state quorum. This proof
starts from the empty `Init`; a future recovered-state initializer must provide
an explicit provenance witness for every pre-existing QC. The retained marker
is the logical certificate, not a persistent signer bitmap.

The indexed expiry action nondeterministically represents crossing the governed
expiry height. It proves byte-silent terminal behavior and replay rejection,
not height passage or real-time expiry latency; implementation and real-network
tests retain those obligations.

The primary count configuration is `AtomicPrivateSettlementV1_3.cfg`.
`AtomicPrivateSettlementV1_255.cfg` exercises the protocol maximum, and
`AtomicPrivateSettlementV1_expiry.cfg` explores abort (including after every
Commit QC), expiry, a crash before or after the terminal outcome, local
reconciliation, and wallet release, with release liveness under `FairSpec`.
The model includes six deliberate mutations, each with a `*_bug.cfg` negative
control:

| Configuration | Mutation | Required violation |
| --- | --- | --- |
| `AtomicPrivateSettlementV1_partial_apply_bug.cfg` | apply one leg | `Safety` (`APSAtomicVisibility`), status 12 |
| `AtomicPrivateSettlementV1_commit_before_prepare_bug.cfg` | Commit before the complete Prepare barrier | `Safety` (`APSAllPrepareBarrier`), status 12 |
| `AtomicPrivateSettlementV1_drop_stage_on_crash_bug.cfg` | lose staged legs on crash | `Safety` (`APSFsyncBeforePrepare`), status 12 |
| `AtomicPrivateSettlementV1_release_stage_before_terminal_bug.cfg` | release a staged reservation before any terminal outcome | `APSStagedReleaseOnlyAfterTerminal`, status 13 |
| `AtomicPrivateSettlementV1_apply_after_abort_bug.cfg` | apply after an abort that followed every Commit QC | `Safety` (`APSSingleTerminalOutcome`), status 12 |
| `AtomicPrivateSettlementV1_release_wallet_before_terminal_bug.cfg` | release the wallet reservation before a terminal failure outcome | `Safety` (`APSWalletReleaseOnlyAfterTerminalFailure`), status 12 |

The primary indexed configuration is
`AtomicPrivateSettlementV1CommitteeFaults_3.cfg`. It permits one finite
validator/auditor/channel fault independently in each of three committees and
selects each crash class nondeterministically. The bounded
`AtomicPrivateSettlementV1CommitteeFaults_2.cfg` is the focused per-committee
fault-model check. The tractable
`AtomicPrivateSettlementV1CommitteeFaults_2_validator_focused.cfg` isolates one
validator-fault budget in each of two committees while disabling the other
fault and crash classes. `AtomicPrivateSettlementV1CommitteeFaults_4_clean.cfg`
extends the clean indexed path to four committees.
`AtomicPrivateSettlementV1CommitteeFaults_expiry.cfg` checks abort, expiry,
replay rejection, local reconciliation, and wallet release for three legs, and
`AtomicPrivateSettlementV1CommitteeFaults_terminal_recovery.cfg` adds one
committee, one coordinator, and one global crash to those terminal paths. The
indexed negative controls are:

| Configuration | Mutation | Required violation |
| --- | --- | --- |
| `AtomicPrivateSettlementV1CommitteeFaults_drop_stage_bug.cfg` | lose a staged record at a committee crash | `APSDurabilityTemporal`, status 13 |
| `AtomicPrivateSettlementV1CommitteeFaults_commit_without_registration_bug.cfg` | certify Commit without the replicated Prepare lock | `Safety` (`APSPrepareRegistrationAndCommitBinding`), status 12 |
| `AtomicPrivateSettlementV1CommitteeFaults_release_stage_without_terminal_bug.cfg` | release a staged reservation before any terminal outcome | `APSStagedReleaseOnlyAfterTerminal`, status 13 |
| `AtomicPrivateSettlementV1CommitteeFaults_apply_after_abort_bug.cfg` | apply after an abort that followed every Commit QC | `Safety` (`APSSingleTerminalOutcome`), status 12 |
| `AtomicPrivateSettlementV1CommitteeFaults_release_wallet_without_terminal_bug.cfg` | release the wallet reservation before a terminal failure outcome | `Safety` (`APSWalletReleaseOnlyAfterTerminalFailure`), status 12 |

Current results are recorded in `MODEL_CHECK_EVIDENCE.md`. These bounded
configurations are not a substitute for the 255-leg count-symmetry run.

The release matrix has twenty configurations: nine that must pass, eight that
must violate `Safety` (status 12), and three that must violate a named action
property (status 13). The runner, the report builder
(`ACTION_PROPERTY_BY_CONFIGURATION` names the property each action-property
control must violate), and `scripts/private_settlement_release_evidence.py`
list the same ordered matrix. The pull-request job runs every count
configuration, the indexed `_2_validator_focused`, `_4_clean` and `_expiry`
configurations, and all eleven negative controls except
`_commit_without_registration_bug`. The indexed `_2`, `_3` (hours on a shared
host), `_terminal_recovery` and `_commit_without_registration_bug`
configurations run only in the complete release matrix, which release evidence
requires.

Run the complete release matrix with the repository-pinned TLA+ toolchain,
once installed. The runner authenticates the TLA+ tools 1.7.4 JAR, fixes the
TLC seed and fingerprint index, preserves stdout and stderr separately, and
requires a clean settled commit before it emits release evidence:

```text
TLA2TOOLS_JAR=<tla2tools.jar> \
JAVA_BIN=<java> \
scripts/formal/run_atomic_private_settlement_tlc.sh \
  --workers <pinned-count> \
  --output-dir <new-evidence-directory>
```

The complete run writes `formal_model_report.json` plus its digest-bound
`formal_model_report.log`. The report's `model_sha256` is the framed aggregate
SHA-256 of both TLA modules and all twenty ordered configuration files, so a
configuration-only change cannot reuse old evidence. Existing evidence paths
are never replaced. Each aggregate entry is encoded as the eight-byte
big-endian UTF-8 path length, the relative path bytes, the eight-byte
big-endian payload length, and the exact file bytes.
Before semantic analysis, the runner copies both modules and every selected
configuration into an owner-only `inputs/` directory and runs exclusively from
those frozen bytes. Long runs therefore cannot mix source revisions if the
checkout changes concurrently. The runner pins `HEAD` before invoking the
toolchain and verifies the same clean commit both before and after report
construction. It also freezes and commit-checks the report builder before
executing it, so a long run cannot consume a later evidence normalizer.

For development or resumable qualification, run one or more allowlisted
configurations explicitly. Partial runs retain their per-configuration logs but
cannot emit the complete release report:

```text
TLA2TOOLS_JAR=<tla2tools.jar> \
scripts/formal/run_atomic_private_settlement_tlc.sh \
  --config AtomicPrivateSettlementV1CommitteeFaults_2.cfg \
  --workers 4 \
  --output-dir <new-partial-evidence-directory>

scripts/formal/run_atomic_private_settlement_tlc.sh --list-configs
```

`--seed`, `--fingerprint-index`, and `--workers` are explicit reproducibility
controls. The seed defaults to `20260829` and the fingerprint index to `0`.
Partial development and pull-request runs may use automatic workers, but the
complete release matrix requires an explicit numeric worker count. The report
is generated only for the exact ordered matrix and checks that count against
every TLC invocation header.

The indexed refinement can also be checked directly with the same authenticated
toolchain:

```text
<java> -cp <tla2tools.jar> tla2sany.SANY \
  formal/private_settlement/AtomicPrivateSettlementV1CommitteeFaults.tla

cd formal/private_settlement
<java> -cp <tla2tools.jar> tlc2.TLC -cleanup -workers auto \
  -config AtomicPrivateSettlementV1CommitteeFaults_2.cfg \
  AtomicPrivateSettlementV1CommitteeFaults.tla
```

Passing this abstraction is necessary evidence, not a substitute for the real
four-validator crash/loss matrix or an independent protocol and cryptography
review.
