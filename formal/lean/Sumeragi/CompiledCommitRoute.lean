import Sumeragi.CertifiedApply
import Sumeragi.CompiledCommitRouteProgram

/-! CommitBlock on the production node's normal route. The generated booleans
record whether the originating call passed the observed action to the effect
handler and whether the handler transferred its two fields to the FIFO. Barrier
state, file acknowledgements and retained object identity use the existing
DriverPipeline and CertifiedApply interpretations. -/
namespace Sumeragi.CompiledCommitRoute

open CertifiedApply

/-- One returned commit is either immediate or a member of the FIFO released
on the persistence worker's successful completion. -/
def effects (driver : DriverPipeline.State) (a : DriverBarrier.Action) (seq : Nat) :=
  let (after, admitted) := DriverPipeline.routeHeld driver a
  match admitted with
  | some action => if forwards true then [action] else []
  | none => if !forwards false && releases true then (DriverPipeline.completeOk after seq).2 else []

/-- The observed commit queue at the effect and enqueue call sites. The
readHead interpretation recovers the same body and QC from each action id. -/
def queue (objects : Actions) (recovery halted : Bool) (prior : List CommitApply.Head)
    (batch : List DriverBarrier.Action) :=
  batch.foldl (fun q a => if callsCommit recovery then
    match objects.readHead a with
    | some h => if appends halted then q ++ [h] else q
    | none => q
    else q) prior

theorem queueRefines (objects : Actions) (recovery halted : Bool) (prior : List CommitApply.Head)
    (batch : List DriverBarrier.Action) :
    queue objects recovery halted prior batch = enqueue objects recovery halted prior batch := by
  cases recovery <;> cases halted <;> simp [queue, enqueue, callsCommit, appends, CommitApply.commit] <;> rfl

theorem queueOrder (driver : DriverPipeline.State) (objects : Actions) (seq : Nat)
    (prior : List CommitApply.Head) (item : CommitInstall.Applied)
    (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq) :
    queue objects false false prior (effects driver (objects.offer item) seq) =
      before objects driver prior ++ [head item] := by
  rw [queueRefines]
  apply CertifiedApply.queueOrder driver objects seq prior item invariant covered

/-- For any finite O1/O2 history on a running executor, the queued commits
followed by the still-held commits equal the original FIFO, the initially-held
commits, and every offered CommitBlock in order. Duplicates remain distinct
positions. No drain or fairness assumption is needed for this prefix result. -/
theorem conservation {start ins outs finish} (history : DriverBarrier.History start ins outs finish)
    (initial : DriverBarrier.Invariant start) (objects : Actions) (prior : List CommitApply.Head) :
    queue objects false false prior outs ++ (DriverBarrier.protectedHeld finish).filterMap objects.readHead =
      prior ++ (DriverBarrier.protectedHeld start).filterMap objects.readHead ++ ins.filterMap objects.readHead := by
  have same := congrArg (List.filterMap objects.readHead) (history.conservation initial).2
  simp only [List.filterMap_append, CertifiedApply.filterHeads] at same
  rw [queueRefines, CertifiedApply.enqueue_eq, List.append_assoc, same, List.append_assoc]

/-- The next CommitBlock after a routed safety record is held in its original
position even when over the byte or action limit. Both record-route branches
raise the barrier using the new sequence from the persistence queue. -/
theorem afterSafetyRecord (driver : DriverPipeline.State) (key : DriverPersistence.Key)
    (contents : Nat) (objects : Actions) (item : CommitInstall.Applied) :
    let after := DriverPipeline.routeRecord driver key contents
    let routed := DriverPipeline.routeHeld after (objects.offer item)
    routed.2 = none ∧ forwards routed.2.isSome = false ∧
      DriverBarrier.protectedHeld routed.1.barrier =
        DriverBarrier.protectedHeld after.barrier ++ [objects.offer item] := by
  let after := DriverPipeline.routeRecord driver key contents
  have pending : after.barrier.pending = some after.writes.last := rfl
  obtain ⟨waiting, held⟩ := CertifiedApply.held objects item pending
  exact ⟨waiting, by rw [waiting]; rfl, held⟩

/-- The failed persistence completion can redirect dependencies onto a newer
record, but its compiled path issues no release. -/
theorem failedCompletion : releases false = false := rfl

/-- If either guard suppresses the commit then that occurrence adds no entry. -/
theorem suppressed (objects : Actions) (prior : List CommitApply.Head) (a : DriverBarrier.Action)
    (recovery halted : Bool) (stopped : recovery = true ∨ halted = true) :
    queue objects recovery halted prior [a] = prior := by
  cases recovery <;> cases halted <;> simp_all [queue, callsCommit, appends]
  cases objects.readHead a <;> rfl

end Sumeragi.CompiledCommitRoute
