import Lean
import Sumeragi.CommitInstall
import Sumeragi.CommitApply
import Sumeragi.CommitWorker
import Sumeragi.ExecutorPrepare
import Sumeragi.ExecutorPublication
import Sumeragi.KuraAppend
import Sumeragi.KuraDurability
import Sumeragi.KuraReopen
import Sumeragi.CrashApplication
import Sumeragi.CertificateBitmap
import Sumeragi.RouteInstall
import Sumeragi.CertifiedApply
import Sumeragi.DelayedApply
import Sumeragi.AvailabilityCompletionQueue
import Sumeragi.DriverFeedback
import Sumeragi.TipWindow
import Sumeragi.HeightResume
import Sumeragi.DriverPipeline
import Sumeragi.DriverBodyHold
import Sumeragi.DriverTimeoutReservation
import Sumeragi.DriverPrepareSigning
import Sumeragi.DriverTick
import Sumeragi.DriverCommitLock
import Sumeragi.DriverOutbox
import Sumeragi.DriverVoteRoute
import Sumeragi.DriverTransport
import Sumeragi.DriverVoteFrame
import Sumeragi.ReceiveVote
import Sumeragi.VoteIngress
import Sumeragi.VotePreimage

/-! Complete queue/barrier methods and the branch/stage programs interpreted in the
reducer and driver pipeline. The checker separately pins their complete callers. -/
open Sumeragi

def main : IO Unit := do
  let routing := [
    ("delayedMaxWants", "const MAX_WANTS: usize = " ++ toString DelayedApply.maxWants ++ ";"),
    ("commitWitnessLimit", "pub const MAX_CONTROL_WITNESS_BYTES: usize = " ++ toString CertifiedApply.witnessLimit ++ ";"),
    ("receiveSigTag", "pub const TAG_SIG: &[u8] = b\"" ++ VotePreimage.signTag ++ "\";"),
    ("receivePrepareKind", "pub const KIND_PREPARE: u8 = 0x0" ++ toString (VotePreimage.kindByte .prepare) ++ ";"),
    ("receiveCommitKind", "pub const KIND_COMMIT: u8 = 0x0" ++ toString (VotePreimage.kindByte .commit) ++ ";"),
    ("receiveHashBytes", "pub const fn as_bytes(&self) -> &[u8;32] { &self.0 }"),
    ("timeoutAttempt", DriverTimeoutReservation.signTimeoutRust),
    ("buildTimeout", DriverTimeoutReservation.buildTimeoutRust),
    ("recordSnapshot", DriverTimeoutReservation.persistRust),
    ("dispatchTick", DriverTick.dispatchTickRust),
    ("actionInventory", String.intercalate " " DriverBarrier.actionNames),
    ("routeRecord", DriverPipeline.routeRecordRust), ("routeHeld", DriverPipeline.routeHeldRust),
    ("routeBodyBound", DriverPipeline.routeBoundRust),
    ("completeAck", DriverPipeline.completeOkRust), ("completeFailure", DriverPipeline.completeErrRust),
    ("installHighQC", DriverCommitLock.installRust),
    ("localKey", DriverOutbox.localKeyRust), ("timeoutRecipients", DriverOutbox.membersRust),
    ("enqueueSend", DriverOutbox.sendRust), ("drainOutputs", DriverOutbox.drainRust),
    ("outputLimit", DriverOutbox.limitRust), ("clearOutputs", DriverOutbox.clearRust),
    ("recoveryGuard", DriverOutbox.recoveryGuardRust), ("forwardBroadcast", DriverOutbox.broadcastRust),
    ("fileOrder", DriverPipeline.fileOrderRust)]
  IO.println (Lean.Json.mkObj ((ExecutorPrepare.rustRules ++ ExecutorPublication.rustRules ++
    KuraAppend.rustRules ++ KuraDurability.rustRules ++ KuraReopen.rustRules ++
    CrashApplication.rustRules ++ CertificateBitmap.rustRules ++ RouteCertificate.rustRules ++ RouteInstall.rustRules ++
    CommitWorker.rustRules ++ CommitInstall.rustRules ++ CommitApply.rustRules ++
    Availability.CompletionQueue.rustRules ++ DelayedApply.rustRules ++ DriverFeedback.rustRules ++ AppliedNotice.rustRules ++
    TipWindow.rustRules ++ HeightResume.rustRules ++ VotePreimage.rustRules ++
    VoteIngress.rustRules ++ ReceiveVote.rustRules ++ VotePool.rustRules ++
    DriverVoteFrame.rustRules ++ DriverTransport.rustRules ++ DriverVoteRoute.rustRules ++
    DriverBarrier.rustRules ++ DriverPersistence.rustRules ++ DriverBodyHold.rustRules ++ DriverTick.rustRules ++
    DriverPrepare.prepareRules ++ DriverTimeoutReservation.restoreRules ++ routing).map
    (fun (key, text) => (key, Lean.Json.str text)))).compress
