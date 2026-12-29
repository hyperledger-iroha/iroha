import FastpqPermitExecution
import FastpqPermitNativeLoad
import FastpqPermitRowsGrant
import FastpqCapturePermit

/-! Composition at each committed batch. Quotes and actual nested charges
are separate inputs. If construction succeeds, apply and cancellation
fetch the instructions from a loaded Core text mapping. The mapping proof
allows an arbitrary sequence of permitted stores since loading. The count
and refusal semantics also cover arbitrary attempts before commitment. -/
namespace Fastpq.Security.PermitBatch
open PermitExecution (encode finalize)
open PermitRowsGrant (Grants Account construct total kept)
open CaptureLedger (Observation)
open CaptureStamp (Saved)
open IteratorMapping (Process Completion)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

def check (slide : Nat) (m : Process) (g : Grants) (quoted actual : List Nat)
    (ws : List CaptureLedger.Row) (xs : List Observation) :
    Option (Account × PermitMir.Answer) := do
  let (account,r) ← construct g quoted actual (ws.map encode)
  let out ← finalize (PermitNativeLoad.run slide m) r xs
  return (account,out)

variable {slide : Nat} {rest : Completion} {prior m : Process}
    {ws : List CaptureLedger.Row} {xs : List Observation}
    {g : Grants} {quoted actual : List Nat}

theorem loaded (placement : PermitNativeLoad.valid slide)
    (writes : CaptureLoading.Stores (PermitNativeLoad.load rest prior slide) m) :
    PermitNativeLoad.run slide m = PermitNative.retire := by
  funext s a
  rw [PermitNativeLoad.run,PermitNativeLoad.agreement placement
    (PermitNativeLoad.retained (PermitNativeLoad.mapping placement) writes)]
  rfl

/-- Funding failures are separate from an executed check returning an error. -/
theorem response (placement : PermitNativeLoad.valid slide)
    (writes : CaptureLoading.Stores (PermitNativeLoad.load rest prior slide) m)
    (g : Grants) (quoted actual : List Nat) (ws : List CaptureLedger.Row) (xs : List Observation) :
    check slide m g quoted actual ws xs =
      (PermitRowsGrant.fund g ws.length quoted actual).map fun u =>
        let s := WritePermits.run ws WritePermits.start xs
        (u,s,PermitMir.status (WritePermits.finish ws s)) := by
  unfold check
  rw [loaded placement writes]
  cases h : PermitRowsGrant.fund g ws.length quoted actual with
  | none => simp only [construct,List.length_map,h,bind,Option.bind,Option.map]
  | some u =>
    have paid : PermitRowsGrant.fund g (ws.map encode).length quoted actual = some u := by
      rw [List.length_map,h]
    obtain ⟨r,ready,done⟩ := PermitRowsGrant.constructed paid
    have rep := PermitRows.built ready
    have width := PermitRows.width rep
    rw [List.length_map] at width
    simp only [done,bind,Option.bind_some,PermitExecution.sealed rep,Option.map_some,
      PermitMir.simulation (s := WritePermits.start) width (Nat.zero_le _),PermitMir.finished ws]
    rfl

theorem accepted (placement : PermitNativeLoad.valid slide)
    (writes : CaptureLoading.Stores (PermitNativeLoad.load rest prior slide) m) :
    (∃ u, check slide m g quoted actual ws xs =
        some (u,⟨ws.length,false⟩,PermitMir.Tag.ok) ∧
      u.remaining = kept ws.length ∧ u.refunds.sum = total ws.length quoted) ↔
    PermitRowsGrant.Valid g ws.length quoted actual ∧
    xs.map WritePermits.Attempt.write = ws ∧ ∀ a ∈ xs, a.applied = true := by
  rw [response placement writes,← WritePermits.accepted_iff]
  let s := WritePermits.run ws WritePermits.start xs
  constructor
  · rintro ⟨u,ok,_,_⟩
    obtain ⟨a,paid,eq⟩ := Option.map_eq_some_iff.mp ok
    have tag : PermitMir.status (WritePermits.finish ws s) = PermitMir.Tag.ok :=
      congrArg (fun z => z.2.2) eq
    refine ⟨PermitRowsGrant.funded.mp ⟨a,paid⟩,?_⟩
    change (WritePermits.finish ws s).isNone = true
    cases h : WritePermits.finish ws s <;> rw [h] at tag <;> first | rfl | contradiction
  · rintro ⟨valid,ok⟩
    obtain ⟨u,paid⟩ := PermitRowsGrant.funded.mpr valid
    obtain ⟨left,_,refund,_⟩ := PermitRowsGrant.charged paid
    have complete : WritePermits.finish ws s = none := Option.isNone_iff_eq_none.mp ok
    obtain ⟨clean,count⟩ := WritePermits.finish_ok.mp complete
    have last : s = ⟨ws.length,false⟩ := by
      exact (congrArg (fun n => WritePermits.Cursor.mk n s.failed) count).trans
        (congrArg (WritePermits.Cursor.mk _) clean)
    refine ⟨u,?_,left,refund⟩
    rw [paid,Option.map_some]
    change some (u,s,PermitMir.status (WritePermits.finish ws s)) = _
    rw [complete,last]
    rfl

def Backed (s : Saved) (b : CaptureBatch.Batch) (z : Saved) :=
  ∃ ws xs, RemovalOrder.ordering b.removal (CaptureLedger.plan (CaptureBatch.added s b)) = some ws ∧
    CaptureLedger.observe s.ledger b.actions = some (xs,z.ledger) ∧
    ∀ slide rest prior m g quoted actual, PermitNativeLoad.valid slide →
      CaptureLoading.Stores (PermitNativeLoad.load rest prior slide) m →
      ((∃ u, check slide m g quoted actual ws xs =
          some (u,⟨ws.length,false⟩,PermitMir.Tag.ok) ∧
        u.remaining = kept ws.length ∧ u.refunds.sum = total ws.length quoted) ↔
        PermitRowsGrant.Valid g ws.length quoted actual)

theorem executed {c s b z} (done : CaptureBatch.Committed c s b z) : Backed s b z := by
  obtain ⟨ws,xs,order,obs,exactRows,all,_⟩ := done.writes
  refine ⟨ws,xs,order,obs,?_⟩
  intro slide rest prior m g quoted actual placed writes
  rw [accepted placed writes]
  exact ⟨And.left,fun h => ⟨h,exactRows,all⟩⟩

inductive Batches : Saved → List CaptureBatch.Batch → Saved → Prop
  | nil (s) : Batches s [] s
  | cons {s b v bs z} (one : Backed s b v) (rest : Batches v bs z) : Batches s (b::bs) z

theorem every {c s bs z} (done : CaptureArchive.Steps c s bs z) : Batches s bs z := by
  induction done with
  | nil => exact .nil _
  | cons one _ ih => exact .cons (executed one) ih

end Fastpq.Security.PermitBatch
