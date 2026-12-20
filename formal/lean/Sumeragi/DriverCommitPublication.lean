import Sumeragi.DriverCommitLock
import Sumeragi.DriverVoteRoute

/-! A Commit network action in the reducer's output has an identified PrepareQC,
signing slot, signature and route. Compose it with the covering lock receipt
and the driver's unicast/broadcast FIFO at the same height. -/
namespace Sumeragi.DriverCommitPublication
open DriverVoteRoute DriverCommitLock DriverTimeoutRelease DriverPersistence DriverPipeline DriverOutbox

structure PacketCodec where
  id : SignedCommit → Nat
  read : Nat → Option SignedCommit
  roundTrip : ∀ v, read (id v) = some v

/-- Invert an observed network output. Neither a signature nor a successful
admission predicate is assumed. Pool-only actions, a closed timeout fence,
a stale high QC and a signer refusal cannot produce this observation. -/
theorem origin {s : CommitSite} {r : Routing} {sign : Nat → CommitFields → Option Nat}
    (codec : PacketCodec) {d : Delivery} (emitted : .network d ∈ tryCommit s r sign codec.id) :
    ∃ slot index sig value, s.signer = some (slot,index) ∧ s.high = some ⟨s.view,value⟩ ∧
      sign slot (s.fields value) = some sig ∧
      let vote : SignedCommit := ⟨s.fields value,index,sig⟩
      route r (codec.id vote) = some d ∧ codec.read d.action.id = some vote ∧
      tryCommit s r sign codec.id = [.persist,.network d,.pool (codec.id vote)] := by
  let blocked := SigningRefinement.voteFenced s.timeout s.view.val || s.cached || !s.hasSafety
  cases me : s.signer with
  | none => simp [tryCommit,me] at emitted
  | some who =>
    obtain ⟨slot,index⟩ := who
    cases guard' : blocked with
    | true =>
      dsimp only [blocked] at guard'
      simp [tryCommit,me,guard'] at emitted
    | false =>
      dsimp only [blocked] at guard'
      cases selected : CommitSelection.select s.high s.view false with
      | none => simp [tryCommit,me,guard',selected] at emitted
      | some x =>
        by_cases stage : s.inSetA = false ∧ r.stage.toNat = 0
        · simp [tryCommit,me,guard',selected,stage] at emitted
        · cases signed : sign slot (s.fields x) with
          | none => simp [tryCommit,me,guard',selected,stage,recordCommit,signed,DriverVoteRoute.cast] at emitted
          | some sig =>
            let vote : SignedCommit := ⟨s.fields x,index,sig⟩
            have form : tryCommit s r sign codec.id =
                .persist :: (((route r (codec.id vote)).map Observation.network).toList ++ [.pool (codec.id vote)]) := by
              simp [tryCommit,me,guard',selected,stage,recordCommit,signed,cast_success,vote]
            rw [form] at emitted
            cases target : route r (codec.id vote) with
            | none => simp [target] at emitted
            | some delivery =>
              have same : d = delivery := by simpa [target] using emitted
              subst delivery
              have id := (deliveryShape target).1
              exact ⟨slot,index,sig,x,rfl,(CommitSelection.select_iff ..).mp selected,signed,target,
                by rw [id]; exact codec.roundTrip _, by simpa [target] using form⟩

/-- Route the emitted reservation and Commit packet against the same owner file.
The disk witness belongs to the most recent accepted same-key write, even if a
different record completion releases the held occurrence. -/
theorem polledCommit {C : Committee} {h : History C} {p : Projection} {s : CommitSite} {r : Routing}
    (keyAt : Nat → Nat) (codec : PacketCodec) (fileCodec : DriverFileWorker.Codec)
    (log : List DriverFileWorker.Invocation) (sign : Nat → CommitFields → Option Nat) {d : Delivery}
    (emitted : .network d ∈ tryCommit s r sign codec.id)
    {initial : Cert} (lock : s.high = some initial.candidate)
    (owner : ∀ slot index, s.signer = some (slot,index) → p.key = ⟨s.instanceId,keyAt slot⟩)
    {originSeq q kernel} (path : DriverCommitLock.Trace h p (DriverFileWorker.Written fileCodec.encode log)
      initial originSeq d.action q kernel)
    (job : DriverFileWorker.Completion) (seen : job.observed log) (flight : kernel.writes.flight = some job.entry)
    (kept : job.full = false ∨ job.ok fileCodec.encode = true) (now : Time)
    (before after : List DriverBarrier.Action) (release : (job.finish fileCodec.encode kernel now).2 = before ++ d.action :: after)
    (own : List Nat) (otherTargets : DriverBarrier.Action → List Nat) (otherOps : DriverBarrier.Action → List Op)
    (old : List Op) (service : List (List Op)) (remote : recipients own d.peers ≠ [])
    (enough : (old ++ before.flatMap (operations own (destinations d otherTargets) otherOps)).length / limit < service.length) :
    ∃ slot index sig value w bytes next,
      let vote : SignedCommit := ⟨s.fields value,index,sig⟩
      s.signer = some (slot,index) ∧ sign slot (s.fields value) = some sig ∧ codec.read d.action.id = some vote ∧
      s.high = some ⟨s.view,value⟩ ∧
      (polls (old ++ (job.finish fileCodec.encode kernel now).2.flatMap
        (operations own (destinations d otherTargets) otherOps)) service)[
          (old ++ before.flatMap (operations own (destinations d otherTargets) otherOps)).length]? =
            some (.send (recipients own d.peers) (codec.id vote)) ∧
      w ∈ log ∧ w.key = ⟨s.instanceId,keyAt slot⟩ ∧ originSeq ≤ w.seq ∧
      lastFile p.key (job.finish fileCodec.encode kernel now).1.receipts = some (DriverFileWorker.owned w) ∧
      (DriverFileWorker.run fileCodec.encode w).1.acknowledged = some bytes ∧
      (fileCodec.read p.key bytes).bind p.decode = some next ∧ DriverCommitLock.Certified h next ∧
      s.view ≤ next.candidate.view ∧ (s.view = next.candidate.view → next = initial) ∧
      (HonestRules h → CommitQC h s.view.val value → next.candidate.value = value) := by
  have member' : d.action ∈ (job.finish fileCodec.encode kernel now).2 := by rw [release]; simp
  obtain ⟨done,ack⟩ := DriverFileWorker.Completion.releasing seen flight kept member'
  rw [done] at release ⊢
  obtain ⟨slot,index,sig,value,me,high,signs,route',packet,_⟩ := origin codec emitted
  have same := Option.some.inj (lock.symm.trans high)
  have view : initial.candidate.view = s.view := congrArg CommitSelection.Candidate.view same
  have val : initial.candidate.value = value := congrArg CommitSelection.Candidate.value same
  have member : d.action ∈ (completeOk kernel job.entry.seq).2 := by rw [release]; simp
  obtain ⟨n,token,next,lo,last,written,decoded,cert,bound,eq,agrees⟩ := releasedLock path ack member
  obtain ⟨w,inLog,bytes,entry,num,key,file,read⟩ := DriverFileWorker.recordReceipt written
  refine ⟨slot,index,sig,value,w,bytes,next,me,signs,packet,high,?_,inLog,key.trans (owner slot index me),
    num ▸ lo,entry ▸ last,file,by simp [read,decoded],cert,?_,?_,?_⟩
  · rw [release]; exact releasedToPollAt route' own otherTargets otherOps old before after service remote enough
  · simpa only [← view] using bound
  · simpa only [← view] using eq
  · simpa only [← view,← val] using agrees

end Sumeragi.DriverCommitPublication
