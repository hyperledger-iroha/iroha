---- MODULE AtomicPrivateSettlementV1 ----
EXTENDS Naturals

(***************************************************************************
Abstract safety and bounded-liveness model for AtomicPrivateSettlementV1.

Legs are represented by monotonically increasing certified counts. This is a
symmetry reduction: all legs execute the same state machine, canonical leg
order is checked by the implementation, and no transition depends on a
leg-local secret. The reduction makes LegCount = 255 practical while retaining
the global all-Prepare, all-Commit, and all-or-none application barriers.

With PerLegAuditGating = TRUE each leg advances on its own, as validators do:
a leg is audited once its sidecar is certified, staged once audited, and
Prepare-certified once staged, while other legs may still be collecting. Only
the global Prepare registration waits for every leg. With FALSE every leg
waits for the whole bundle to be audited before staging (the sponsor's
barrier ordering); that ordering is a subset of the per-leg behaviours and is
used only where the per-leg state space is too large to enumerate.

The global terminal outcome (finalization, sponsor abort or expiry) is one
committed global transition. It removes the replicated Prepare lock but not
the participants' local staged reservations. ReconcileLocalStage releases
those later, only after a terminal outcome is committed and only while the
participant process is online, so a crash can fall between the global
outcome and the local release. A sponsor abort is accepted at any point
before finalization, including after every Commit QC. The sponsor wallet's
reservation is released only after a committed abort or expiry.

"Fixed" is the production protocol. The other modes are deliberate mutations
used to demonstrate that the properties detect partial application, Commit
before the all-Prepare barrier, loss of a durable staged delta on restart,
release of a local reservation before any terminal outcome, application after
a committed abort, and wallet release before a terminal failure outcome.
The complete Prepare barrier is registered in global state before Commit; a
Commit QC retains the exact registered bundle identity after that live lock is
released by finalization, abort, or expiry.
***************************************************************************)

CONSTANTS
  LegCount,
  CommitteeSize,
  Quorum,
  AvailableValidators,
  AuditorAvailable,
  GlobalQuorumAvailable,
  InitialHeight,
  ExpiryHeight,
  MaxCrashes,
  AllowAbort,
  AllowExpiry,
  PerLegAuditGating,
  Mode

Modes ==
  {"Fixed", "PartialApply", "CommitBeforeAllPrepare", "DropStageOnCrash",
   "ReleaseStageBeforeTerminal", "ApplyAfterAbort",
   "ReleaseWalletBeforeTerminal"}
BundleIdentities == {"None", "CompleteBundle"}
Phases ==
  {"Collecting", "Audited", "Prepared", "CommitCertified",
   "Finalized", "Aborted", "Expired"}
TerminalPhases == {"Finalized", "Aborted", "Expired"}
TerminalFailurePhases == {"Aborted", "Expired"}

VARIABLES
  phase,
  height,
  certifiedSidecars,
  auditedLegs,
  stagedLegs,
  prepareQcs,
  preparedBundleDigest,
  prepareRegistration,
  commitQcs,
  commitBundleIdentity,
  carrierDurable,
  globallyAppliedLegs,
  applyCount,
  receiptDurable,
  abortRecorded,
  walletReleased,
  online,
  crashesRemaining,
  replayRejected

vars ==
  <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
    prepareQcs, preparedBundleDigest, prepareRegistration, commitQcs,
    commitBundleIdentity, carrierDurable,
    globallyAppliedLegs, applyCount, receiptDurable, abortRecorded,
    walletReleased, online, crashesRemaining, replayRejected>>

Init ==
  /\ Mode \in Modes
  /\ LegCount \in 2..255
  /\ CommitteeSize = 4
  /\ Quorum = 3
  /\ AvailableValidators \in 0..CommitteeSize
  /\ InitialHeight \in Nat
  /\ ExpiryHeight > InitialHeight
  /\ MaxCrashes \in Nat
  /\ PerLegAuditGating \in BOOLEAN
  /\ phase = "Collecting"
  /\ height = InitialHeight
  /\ certifiedSidecars = 0
  /\ auditedLegs = 0
  /\ stagedLegs = 0
  /\ prepareQcs = 0
  /\ preparedBundleDigest = FALSE
  /\ prepareRegistration = "None"
  /\ commitQcs = 0
  /\ commitBundleIdentity = "None"
  /\ carrierDurable = FALSE
  /\ globallyAppliedLegs = 0
  /\ applyCount = 0
  /\ receiptDurable = FALSE
  /\ abortRecorded = FALSE
  /\ walletReleased = FALSE
  /\ online = TRUE
  /\ crashesRemaining = MaxCrashes
  /\ replayRejected = FALSE

(* A leg may stage and collect Prepare votes once it is itself audited
   (committee.rs and sidecar_store.rs check only the leg's own lifecycle),
   or, in the barrier ordering, once the whole bundle is audited. *)
LegPrepareOpen ==
  IF PerLegAuditGating
    THEN phase \in {"Collecting", "Audited"}
    ELSE phase = "Audited" /\ auditedLegs = LegCount

UploadCertifiedSidecar ==
  /\ online
  /\ phase = "Collecting"
  /\ AvailableValidators >= Quorum
  /\ certifiedSidecars < LegCount
  /\ certifiedSidecars' = certifiedSidecars + 1
  /\ UNCHANGED <<phase, height, auditedLegs, stagedLegs, prepareQcs,
                  preparedBundleDigest, prepareRegistration, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

AuditOneLeg ==
  /\ online
  /\ phase \in {"Collecting", "Audited"}
  /\ AuditorAvailable
  /\ IF PerLegAuditGating
       THEN auditedLegs < certifiedSidecars
       ELSE certifiedSidecars = LegCount
  /\ auditedLegs < LegCount
  /\ auditedLegs' = auditedLegs + 1
  /\ phase' = IF auditedLegs + 1 = LegCount THEN "Audited" ELSE phase
  /\ UNCHANGED <<height, certifiedSidecars, stagedLegs, prepareQcs,
                  preparedBundleDigest, prepareRegistration, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

DurablyStageOneLeg ==
  /\ online
  /\ LegPrepareOpen
  /\ stagedLegs < auditedLegs
  /\ stagedLegs' = stagedLegs + 1
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, prepareQcs,
                  preparedBundleDigest, prepareRegistration, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

CertifyOnePrepare ==
  /\ online
  /\ LegPrepareOpen
  /\ AvailableValidators >= Quorum
  /\ prepareQcs < stagedLegs
  /\ prepareQcs' = prepareQcs + 1
  /\ preparedBundleDigest' = (prepareQcs + 1 = LegCount)
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareRegistration, commitQcs, commitBundleIdentity,
                  carrierDurable, globallyAppliedLegs, applyCount,
                  receiptDurable, abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

RegisterCompletePrepareBundle ==
  /\ online
  /\ phase = "Audited"
  /\ prepareQcs = LegCount
  /\ preparedBundleDigest
  /\ GlobalQuorumAvailable
  /\ prepareRegistration = "None"
  /\ prepareRegistration' = "CompleteBundle"
  /\ phase' = "Prepared"
  /\ UNCHANGED <<height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, commitQcs,
                  commitBundleIdentity, carrierDurable, globallyAppliedLegs,
                  applyCount, receiptDurable, abortRecorded, walletReleased,
                  online, crashesRemaining, replayRejected>>

CertifyOneCommit ==
  /\ online
  /\ AvailableValidators >= Quorum
  /\ commitQcs < LegCount
  /\ IF Mode = "CommitBeforeAllPrepare"
        THEN /\ phase \in {"Audited", "Prepared"}
             /\ prepareQcs > 0
        ELSE /\ phase = "Prepared"
             /\ prepareQcs = LegCount
             /\ preparedBundleDigest
             /\ prepareRegistration = "CompleteBundle"
  /\ (commitQcs = 0 \/ commitBundleIdentity = prepareRegistration)
  /\ commitQcs' = commitQcs + 1
  /\ commitBundleIdentity' = prepareRegistration
  /\ phase' = IF commitQcs + 1 = LegCount THEN "CommitCertified" ELSE phase
  /\ UNCHANGED <<height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, prepareRegistration,
                  carrierDurable, globallyAppliedLegs, applyCount,
                  receiptDurable, abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

PersistCarrier ==
  /\ online
  /\ phase = "CommitCertified"
  /\ commitQcs = LegCount
  /\ prepareRegistration = "CompleteBundle"
  /\ commitBundleIdentity = prepareRegistration
  /\ ~carrierDurable
  /\ carrierDurable' = TRUE
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, prepareRegistration,
                  commitQcs, commitBundleIdentity,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

(* One global StateTransaction. The receipt planner refuses a bundle with an
   abort record or without its exact live staged-lock rows, and the pool
   transition refuses a height past expiry. Local staged reservations are not
   touched here. *)
ApplyGlobalTransaction ==
  /\ online
  /\ GlobalQuorumAvailable
  /\ applyCount = 0
  /\ commitQcs = LegCount
  /\ commitBundleIdentity = "CompleteBundle"
  /\ carrierDurable
  /\ IF Mode = "ApplyAfterAbort"
        THEN phase \in {"CommitCertified", "Aborted"}
        ELSE /\ phase = "CommitCertified"
             /\ prepareRegistration = "CompleteBundle"
             /\ ~abortRecorded
             /\ height <= ExpiryHeight
  /\ globallyAppliedLegs' = IF Mode = "PartialApply" THEN 1 ELSE LegCount
  /\ applyCount' = 1
  /\ receiptDurable' = TRUE
  /\ prepareRegistration' = "None"
  /\ phase' = "Finalized"
  /\ UNCHANGED <<height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, commitQcs,
                  commitBundleIdentity, carrierDurable, abortRecorded,
                  walletReleased, online, crashesRemaining, replayRejected>>

RejectReplay ==
  /\ online
  /\ phase \in TerminalPhases
  /\ ~replayRejected
  /\ replayRejected' = TRUE
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, prepareRegistration,
                  commitQcs, commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online, crashesRemaining>>

(* The sponsor's abort carrier. It is accepted until a receipt exists,
   including after every Commit QC: the abort planner refuses only an
   existing receipt or a different abort record, and a non-Expired reason
   requires a height at or below expiry. *)
AbortBeforeFinality ==
  /\ AllowAbort
  /\ online
  /\ phase \in {"Collecting", "Audited", "Prepared", "CommitCertified"}
  /\ ~abortRecorded
  /\ height <= ExpiryHeight
  /\ abortRecorded' = TRUE
  /\ phase' = "Aborted"
  /\ prepareRegistration' = "None"
  /\ UNCHANGED <<height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  walletReleased, online, crashesRemaining, replayRejected>>

(* Block-start expiry removes the staged-lock rows of a bundle whose expiry
   height has passed. *)
ExpireBeforeFinality ==
  /\ AllowExpiry
  /\ online
  /\ phase \notin TerminalPhases
  /\ height <= ExpiryHeight
  /\ height' = ExpiryHeight + 1
  /\ phase' = "Expired"
  /\ prepareRegistration' = "None"
  /\ UNCHANGED <<certifiedSidecars, auditedLegs, stagedLegs, prepareQcs,
                  preparedBundleDigest, commitQcs, commitBundleIdentity,
                  carrierDurable, globallyAppliedLegs, applyCount,
                  receiptDurable, abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

(* Local reconciliation: a participant persists the authenticated terminal
   outcome and then releases one leg's staged reservation. *)
ReconcileLocalStage ==
  /\ online
  /\ stagedLegs > 0
  /\ (phase \in TerminalPhases \/ Mode = "ReleaseStageBeforeTerminal")
  /\ stagedLegs' = stagedLegs - 1
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, prepareQcs,
                  preparedBundleDigest, prepareRegistration, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, online,
                  crashesRemaining, replayRejected>>

(* The sponsor wallet releases the inputs it reserved for the bundle only
   after an authenticated abort or expiry outcome. After finalization those
   inputs are spent and stay reserved. *)
ReleaseWallet ==
  /\ online
  /\ ~walletReleased
  /\ (phase \in TerminalFailurePhases \/ Mode = "ReleaseWalletBeforeTerminal")
  /\ walletReleased' = TRUE
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, prepareRegistration,
                  commitQcs, commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, online, crashesRemaining, replayRejected>>

LocalCleanupPending ==
  \/ stagedLegs > 0
  \/ phase \in TerminalFailurePhases /\ ~walletReleased

(* A crash may fall anywhere before the terminal outcome and in the window
   between the terminal outcome and the local release. *)
Crash ==
  /\ online
  /\ (phase \notin TerminalPhases \/ LocalCleanupPending)
  /\ crashesRemaining > 0
  /\ online' = FALSE
  /\ crashesRemaining' = crashesRemaining - 1
  /\ stagedLegs' = IF Mode = "DropStageOnCrash" THEN 0 ELSE stagedLegs
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, prepareQcs,
                  preparedBundleDigest, prepareRegistration, commitQcs,
                  commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, replayRejected>>

Restart ==
  /\ ~online
  /\ online' = TRUE
  /\ UNCHANGED <<phase, height, certifiedSidecars, auditedLegs, stagedLegs,
                  prepareQcs, preparedBundleDigest, prepareRegistration,
                  commitQcs, commitBundleIdentity, carrierDurable,
                  globallyAppliedLegs, applyCount, receiptDurable,
                  abortRecorded, walletReleased, crashesRemaining,
                  replayRejected>>

TerminalIdle ==
  /\ phase \in TerminalPhases
  /\ UNCHANGED vars

Next ==
  \/ UploadCertifiedSidecar
  \/ AuditOneLeg
  \/ DurablyStageOneLeg
  \/ CertifyOnePrepare
  \/ RegisterCompletePrepareBundle
  \/ CertifyOneCommit
  \/ PersistCarrier
  \/ ApplyGlobalTransaction
  \/ RejectReplay
  \/ AbortBeforeFinality
  \/ ExpireBeforeFinality
  \/ ReconcileLocalStage
  \/ ReleaseWallet
  \/ Crash
  \/ Restart
  \/ TerminalIdle

Spec == Init /\ [][Next]_vars

FairSpec ==
  Spec
  /\ WF_vars(UploadCertifiedSidecar)
  /\ WF_vars(AuditOneLeg)
  /\ WF_vars(DurablyStageOneLeg)
  /\ WF_vars(CertifyOnePrepare)
  /\ WF_vars(RegisterCompletePrepareBundle)
  /\ WF_vars(CertifyOneCommit)
  /\ WF_vars(PersistCarrier)
  /\ WF_vars(ApplyGlobalTransaction)
  /\ WF_vars(ReconcileLocalStage)
  /\ WF_vars(ReleaseWallet)
  /\ WF_vars(Restart)

TypeOK ==
  /\ phase \in Phases
  /\ height \in Nat
  /\ certifiedSidecars \in 0..LegCount
  /\ auditedLegs \in 0..LegCount
  /\ stagedLegs \in 0..LegCount
  /\ prepareQcs \in 0..LegCount
  /\ commitQcs \in 0..LegCount
  /\ globallyAppliedLegs \in 0..LegCount
  /\ applyCount \in 0..1
  /\ crashesRemaining \in 0..MaxCrashes
  /\ preparedBundleDigest \in BOOLEAN
  /\ prepareRegistration \in BundleIdentities
  /\ carrierDurable \in BOOLEAN
  /\ commitBundleIdentity \in BundleIdentities
  /\ receiptDurable \in BOOLEAN
  /\ abortRecorded \in BOOLEAN
  /\ walletReleased \in BOOLEAN
  /\ online \in BOOLEAN
  /\ replayRejected \in BOOLEAN

APSExactCommitteeQuorum == CommitteeSize = 4 /\ Quorum = 3

(* Each leg is staged only after its own audit, and audited only after its
   own certified sidecar. *)
APSAuditBeforeStage ==
  /\ stagedLegs <= auditedLegs
  /\ auditedLegs <= certifiedSidecars

APSFsyncBeforePrepare ==
  phase \notin TerminalPhases => prepareQcs <= stagedLegs

APSAllPrepareBarrier ==
  /\ (preparedBundleDigest <=> prepareQcs = LegCount)
  /\ (prepareRegistration = "CompleteBundle" =>
       prepareQcs = LegCount /\ preparedBundleDigest)
  /\ (phase \in {"Prepared", "CommitCertified"} =>
       prepareRegistration = "CompleteBundle")
  /\ (commitQcs > 0 =>
       /\ prepareQcs = LegCount
       /\ preparedBundleDigest
       /\ commitBundleIdentity = "CompleteBundle")
  /\ (phase \in TerminalPhases => prepareRegistration = "None")

APSAtomicVisibility ==
  globallyAppliedLegs = 0 \/ globallyAppliedLegs = LegCount

APSNoEarlyVisibility ==
  globallyAppliedLegs > 0 =>
    /\ phase = "Finalized"
    /\ commitQcs = LegCount
    /\ carrierDurable

APSAtMostOnceFinality == applyCount <= 1

(* Abort and expiry leave no global effect. Local staged reservations may
   outlive the outcome until reconciliation; APSStagedReleaseOnlyAfterTerminal
   and APSTerminalOutcomeIsFinal constrain them. *)
APSTerminalFailureIsByteSilent ==
  phase \in TerminalFailurePhases =>
    /\ globallyAppliedLegs = 0
    /\ applyCount = 0
    /\ ~receiptDurable
    /\ prepareRegistration = "None"

APSReceiptMatchesAtomicState ==
  receiptDurable <=>
    (phase = "Finalized" /\ globallyAppliedLegs = LegCount /\ applyCount = 1
     /\ prepareRegistration = "None")

(* A committed abort record or a passed expiry height excludes any
   application and any receipt: exactly one terminal outcome exists. *)
APSSingleTerminalOutcome ==
  /\ abortRecorded =>
       /\ phase = "Aborted"
       /\ globallyAppliedLegs = 0
       /\ applyCount = 0
       /\ ~receiptDurable
  /\ height > ExpiryHeight =>
       /\ phase = "Expired"
       /\ globallyAppliedLegs = 0
       /\ applyCount = 0
       /\ ~receiptDurable

(* The wallet releases its reserved inputs only after a committed abort or
   expiry, so a released input can never also be spent by this bundle. *)
APSWalletReleaseOnlyAfterTerminalFailure ==
  walletReleased =>
    /\ phase \in TerminalFailurePhases
    /\ globallyAppliedLegs = 0
    /\ applyCount = 0
    /\ ~receiptDurable

Safety ==
  /\ TypeOK
  /\ APSExactCommitteeQuorum
  /\ APSAuditBeforeStage
  /\ APSFsyncBeforePrepare
  /\ APSAllPrepareBarrier
  /\ APSAtomicVisibility
  /\ APSNoEarlyVisibility
  /\ APSAtMostOnceFinality
  /\ APSTerminalFailureIsByteSilent
  /\ APSReceiptMatchesAtomicState
  /\ APSSingleTerminalOutcome
  /\ APSWalletReleaseOnlyAfterTerminalFailure

(* A crash or restart cannot change the globally replicated Prepare lock. The
   lock is cleared only by an explicit terminal protocol transition. *)
PrepareRegistrationCrashRecoveryStep ==
  /\ (online /\ ~online' => prepareRegistration' = prepareRegistration)
  /\ (~online /\ online' => prepareRegistration' = prepareRegistration)

APSPrepareRegistrationCrashRecoveryTemporal ==
  [][PrepareRegistrationCrashRecoveryStep]_vars

(* A local staged reservation is released only from a state in which a
   terminal outcome is already committed, by a live process, and never by a
   crash. *)
StagedReleaseStep ==
  stagedLegs' < stagedLegs =>
    /\ phase \in TerminalPhases
    /\ phase' = phase
    /\ online
    /\ online'

APSStagedReleaseOnlyAfterTerminal == [][StagedReleaseStep]_vars

(* Once a terminal outcome is committed, no step changes it: no new
   certificate, registration, application, receipt or abort, whatever local
   reservations remain. *)
TerminalOutcomeIsFinalStep ==
  phase \in TerminalPhases =>
    /\ phase' = phase
    /\ height' = height
    /\ prepareQcs' = prepareQcs
    /\ commitQcs' = commitQcs
    /\ prepareRegistration' = prepareRegistration
    /\ carrierDurable' = carrierDurable
    /\ globallyAppliedLegs' = globallyAppliedLegs
    /\ applyCount' = applyCount
    /\ receiptDurable' = receiptDurable
    /\ abortRecorded' = abortRecorded

APSTerminalOutcomeIsFinal == [][TerminalOutcomeIsFinalStep]_vars

BoundedLivenessAssumptions ==
  /\ Mode = "Fixed"
  /\ ~AllowAbort
  /\ ~AllowExpiry
  /\ AuditorAvailable
  /\ GlobalQuorumAvailable
  /\ AvailableValidators >= Quorum
  /\ ExpiryHeight > InitialHeight + MaxCrashes

(* Finalization and release of every local staged reservation are both
   eventually reached. *)
APSEventuallyFinalized ==
  BoundedLivenessAssumptions => <> (phase = "Finalized" /\ stagedLegs = 0)

APSLocalStageEventuallyReleased ==
  (phase \in TerminalPhases) ~> (stagedLegs = 0)

APSWalletEventuallyReleased ==
  (phase \in TerminalFailurePhases) ~> walletReleased

=============================================================================
