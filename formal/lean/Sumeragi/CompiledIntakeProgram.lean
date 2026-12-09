import Sumeragi.CommitInstall
import Sumeragi.AppliedNotice
import Sumeragi.TipWindow
import Sumeragi.DispatchSemantics

/-! Generated from production rustc MIR by sumeragi_intake_mir.py. -/
namespace Sumeragi.CompiledIntake

/-- Reducer functions on a call chain from a public entry to commit_height or
install_commit. -/
inductive Fn where
  | handle
  | new
  | acceptProposal
  | advanceTo
  | afterBody
  | castVote
  | checkHeld
  | checkJustify
  | commitHeight
  | enterHeight
  | finishCall
  | installCommit
  | maybeExecute
  | onBlockApplied
  | onBody
  | onCurrent
  | onExecuted
  | onMessage
  | onNextHeight
  | onNextProposal
  | onOutcome
  | onPayloadAuthored
  | onProposal
  | onProposalAdmissionRecovered
  | onQc
  | onRoundMessage
  | onStatus
  | onTc
  | onTick
  | onTimeout
  | onVerifiedTc
  | onVote
  | poolInsert
  | processSyncBuffer
  | propose
  | proposeBlock
  | raiseStage
  | rebroadcast
  | rejectPayload
  | resendRecordedProposal
  | restore
  | restoreRound
  | retryCertificates
  | sendProposal
  | signTimeout
  | signedDefect
  | stageTick
  | timeoutInsert
  | tryCommit
  | tryFormQc
  | tryFormTc
  | tryPrepare
  | tryRepropose
  deriving DecidableEq, Repr

/-- The constructors of `Fn`, in declaration order. -/
def functions : List Fn := [.handle, .new, .acceptProposal, .advanceTo, .afterBody, .castVote, .checkHeld, .checkJustify, .commitHeight, .enterHeight, .finishCall, .installCommit, .maybeExecute, .onBlockApplied, .onBody, .onCurrent, .onExecuted, .onMessage, .onNextHeight, .onNextProposal, .onOutcome, .onPayloadAuthored, .onProposal, .onProposalAdmissionRecovered, .onQc, .onRoundMessage, .onStatus, .onTc, .onTick, .onTimeout, .onVerifiedTc, .onVote, .poolInsert, .processSyncBuffer, .propose, .proposeBlock, .raiseStage, .rebroadcast, .rejectPayload, .resendRecordedProposal, .restore, .restoreRound, .retryCertificates, .sendProposal, .signTimeout, .signedDefect, .stageTick, .timeoutInsert, .tryCommit, .tryFormQc, .tryFormTc, .tryPrepare, .tryRepropose]

/-- Every direct call between those functions (caller, callee). -/
def calls : List (Fn × Fn) := [(.acceptProposal, .maybeExecute),
    (.advanceTo, .propose),
    (.afterBody, .maybeExecute),
    (.afterBody, .resendRecordedProposal),
    (.afterBody, .tryRepropose),
    (.castVote, .poolInsert),
    (.checkHeld, .signTimeout),
    (.checkJustify, .onVerifiedTc),
    (.commitHeight, .enterHeight),
    (.commitHeight, .installCommit),
    (.enterHeight, .propose),
    (.enterHeight, .restoreRound),
    (.finishCall, .processSyncBuffer),
    (.handle, .finishCall),
    (.handle, .onBlockApplied),
    (.handle, .onBody),
    (.handle, .onExecuted),
    (.handle, .onMessage),
    (.handle, .onPayloadAuthored),
    (.handle, .onProposalAdmissionRecovered),
    (.handle, .onTick),
    (.maybeExecute, .onOutcome),
    (.new, .finishCall),
    (.new, .restore),
    (.onBlockApplied, .enterHeight),
    (.onBlockApplied, .maybeExecute),
    (.onBody, .afterBody),
    (.onCurrent, .onProposal),
    (.onCurrent, .onQc),
    (.onCurrent, .onTc),
    (.onCurrent, .onTimeout),
    (.onCurrent, .onVote),
    (.onExecuted, .maybeExecute),
    (.onExecuted, .onOutcome),
    (.onMessage, .onRoundMessage),
    (.onMessage, .onStatus),
    (.onNextHeight, .onNextProposal),
    (.onNextProposal, .commitHeight),
    (.onNextProposal, .onProposal),
    (.onOutcome, .rejectPayload),
    (.onOutcome, .tryPrepare),
    (.onPayloadAuthored, .proposeBlock),
    (.onProposal, .acceptProposal),
    (.onProposal, .checkHeld),
    (.onProposal, .checkJustify),
    (.onProposal, .signedDefect),
    (.onProposalAdmissionRecovered, .resendRecordedProposal),
    (.onQc, .advanceTo),
    (.onQc, .commitHeight),
    (.onQc, .raiseStage),
    (.onQc, .tryCommit),
    (.onRoundMessage, .onCurrent),
    (.onRoundMessage, .onNextHeight),
    (.onStatus, .commitHeight),
    (.onStatus, .onQc),
    (.onStatus, .onTc),
    (.onTc, .onVerifiedTc),
    (.onTick, .rebroadcast),
    (.onTick, .signTimeout),
    (.onTick, .stageTick),
    (.onTimeout, .onQc),
    (.onTimeout, .timeoutInsert),
    (.onVerifiedTc, .advanceTo),
    (.onVerifiedTc, .onQc),
    (.onVote, .poolInsert),
    (.poolInsert, .raiseStage),
    (.poolInsert, .tryFormQc),
    (.processSyncBuffer, .commitHeight),
    (.propose, .proposeBlock),
    (.proposeBlock, .sendProposal),
    (.raiseStage, .tryCommit),
    (.raiseStage, .tryPrepare),
    (.rebroadcast, .resendRecordedProposal),
    (.rebroadcast, .retryCertificates),
    (.rebroadcast, .signTimeout),
    (.rebroadcast, .tryCommit),
    (.rebroadcast, .tryPrepare),
    (.rejectPayload, .signTimeout),
    (.resendRecordedProposal, .sendProposal),
    (.restore, .enterHeight),
    (.restore, .installCommit),
    (.restoreRound, .poolInsert),
    (.restoreRound, .propose),
    (.restoreRound, .timeoutInsert),
    (.restoreRound, .tryCommit),
    (.retryCertificates, .tryFormQc),
    (.retryCertificates, .tryFormTc),
    (.sendProposal, .acceptProposal),
    (.signTimeout, .advanceTo),
    (.signTimeout, .timeoutInsert),
    (.signedDefect, .signTimeout),
    (.stageTick, .raiseStage),
    (.timeoutInsert, .signTimeout),
    (.timeoutInsert, .tryFormTc),
    (.tryCommit, .castVote),
    (.tryFormQc, .commitHeight),
    (.tryFormQc, .onQc),
    (.tryFormTc, .onVerifiedTc),
    (.tryPrepare, .castVote),
    (.tryRepropose, .proposeBlock)]

/-- The only public functions on the graph and its only roots. -/
def roots : List Fn := [.handle, .new]

/-- Callees of Core::handle and the dispatcher event that invokes them. -/
def served : List (Fn × CompiledDispatch.EventTag) := [(.onBlockApplied, .blockApplied),
    (.onBody, .bodyAvailable),
    (.onExecuted, .executed),
    (.onMessage, .message),
    (.onPayloadAuthored, .payloadAuthored),
    (.onProposalAdmissionRecovered, .proposalAdmissionRecovered),
    (.onTick, .tick)]

/-- Callees of Core::finish_call and their maintenance step. -/
def maintained : List (Fn × CompiledDispatch.Maintenance) := [(.processSyncBuffer, .processSync)]

inductive PqcVia where
  | wire
  | timeout
  | tc
  | formed
  deriving DecidableEq, Repr

/-- The origin of the QC argument at a call site. -/
inductive Source where
  | argument | formed | proposalParent | statusCommitted | syncEntry | recordParent
  deriving DecidableEq, Repr

/-- The via argument of commit_height: a constant, or the choice compiled in
`onQcCall` from on_qc's own PqcVia argument. -/
inductive Arg where
  | const (via : CommitInstall.Via)
  | pqc
  deriving DecidableEq, Repr

structure CommitSite where
  caller : Fn
  via : Arg
  source : Source
  deriving DecidableEq, Repr

/-- Every call site of commit_height. -/
def commitSites : List CommitSite := [⟨.onNextProposal, .const .parentQC, .proposalParent⟩,
    ⟨.onQc, .pqc, .argument⟩,
    ⟨.onStatus, .const .status, .statusCommitted⟩,
    ⟨.onStatus, .const .status, .statusCommitted⟩,
    ⟨.processSyncBuffer, .const .sync, .syncEntry⟩,
    ⟨.tryFormQc, .const .formed, .formed⟩]

/-- Every call site of install_commit. -/
def installSites : List (Fn × Source) := [(.commitHeight, .argument),
    (.restore, .recordParent)]

/-- Every call site of on_qc and its PqcVia argument. -/
def pqcCalls : List (Fn × PqcVia) := [(.onCurrent, .wire),
    (.onStatus, .wire),
    (.onTimeout, .timeout),
    (.onVerifiedTc, .tc),
    (.tryFormQc, .formed)]

/-- Inputs of on_qc's normal paths to commit_height. -/
structure OnQcReads where
  /-- the QC's `kind` -/
  kind : VotePool.Kind
  /-- the `PqcVia` argument -/
  pqc : PqcVia
  deriving DecidableEq, Repr

/-- The via on_qc passes to commit_height with its QC argument unchanged, or
`none` when no normal path reaches that call. -/
def onQcCall (r : OnQcReads) : Option CommitInstall.Via :=
  if (r.kind == .commit) && !(r.pqc == .formed) then some .qc
  else if (r.kind == .commit) && (r.pqc == .formed) then some .formed
  else none

/-- Observations on process_sync_buffer's normal paths from its loop head
to commit_height. The installed QC is the removed entry's `commit_qc`; the
cache lookup, the verifier and the body lookup are on that QC. -/
structure SyncReads where
  /-- `Core.awaiting` -/
  awaiting : Bool
  /-- `Core.halted.is_some()` -/
  halted : Bool
  /-- `Core.height` -/
  height : UInt64
  /-- `Core.tip.height` -/
  tipHeight : UInt64
  /-- `sync.buffer.remove(&next)` returned an entry, `next` the first uncommitted height -/
  present : Bool
  /-- the entry's `manifest.header.parent_hash` -/
  parentHash : Nat
  /-- `Core.tip.block_hash` -/
  tipHash : Nat
  /-- the entry's `manifest.header.parent_result` -/
  parentResult : Nat
  /-- `Core.tip.result` -/
  tipResult : Nat
  /-- `cert_cache.contains(&entry.commit_qc.digest(crypto))` -/
  cached : Bool
  /-- the entry's `manifest.header.epoch` -/
  headerEpoch : Nat
  /-- `Core.cfg.epoch.id` -/
  configEpoch : Nat
  /-- `Verifier::new(crypto, instance, cfg.epoch.id, cfg.committee).verify_qc(&entry.commit_qc)` is `Ok` -/
  verified : Bool
  /-- `blocks.contains_key(&entry.commit_qc.block_hash)` -/
  held : Bool
  deriving DecidableEq, Repr

/-- A normal path from the loop head reaches `commit_height(entry.commit_qc, Via::Sync)`. -/
def syncReaches (r : SyncReads) : Bool :=
  (!r.awaiting && !r.halted && (r.height == (TipWindow.sat r.tipHeight 1)) && r.present && (r.parentHash == r.tipHash) && (r.parentResult == r.tipResult) && !r.cached && (r.headerEpoch == r.configEpoch) && r.verified && r.held)
  || (!r.awaiting && !r.halted && (r.height == (TipWindow.sat r.tipHeight 1)) && r.present && (r.parentHash == r.tipHash) && (r.parentResult == r.tipResult) && r.cached && (r.headerEpoch == r.configEpoch) && r.held)

/-- Observations on restore's normal paths from the tip read after the
record scan to install_commit, with check_recommit inlined. The installed QC is
a clone of the candidate record's `parent_commit_qc`. -/
structure RestoreReads where
  /-- `recommit_candidate(&records, tip.height)` returned a record -/
  candidate : Bool
  /-- `config(record.height).is_some()` -/
  recordConfig : Bool
  /-- `record_has_round_certificates(record)` -/
  roundCerts : Bool
  /-- `record_round_certificates_verify(record)` -/
  roundVerified : Bool
  /-- `config(tip.height.saturating_add(1))` is present -/
  nextConfig : Bool
  /-- `record.parent_commit_qc` is present -/
  parentPresent : Bool
  /-- the record's `parent_commit_qc.kind` -/
  kind : VotePool.Kind
  /-- the record's `parent_commit_qc.height` -/
  qcHeight : UInt64
  /-- `Core.tip.height` -/
  tipHeight : UInt64
  /-- `next.epoch.contains(qc.height)` -/
  contains : Bool
  /-- `Verifier::new(crypto, record.instance, next.epoch.id, next.committee).verify_qc(qc)` is `Ok`, `next` the configuration of `tip.height + 1` and `qc` the record's parent QC -/
  verified : Bool
  deriving DecidableEq, Repr

/-- A normal path from the tip read reaches `install_commit(record.parent_commit_qc.clone())`. -/
def restoreReaches (r : RestoreReads) : Bool :=
  (r.candidate && !r.recordConfig && !r.roundCerts && r.roundVerified && r.nextConfig && r.parentPresent && (r.kind == .commit) && ((some r.qcHeight) == (AppliedNotice.ahead r.tipHeight 1)) && r.contains && r.verified)
  || (r.candidate && r.recordConfig && r.roundVerified && r.nextConfig && r.parentPresent && (r.kind == .commit) && ((some r.qcHeight) == (AppliedNotice.ahead r.tipHeight 1)) && r.contains && r.verified)

end Sumeragi.CompiledIntake
