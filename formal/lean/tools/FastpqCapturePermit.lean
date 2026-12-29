import FastpqCaptureProducer
import FastpqPermitExecution

/-! Replace both permit outputs used by Core capture with execution of
the row builder, MIR key and permit checks, and linked acknowledgement
and cancellation code. The journal bounds the entire array before the
postcondition or business decision. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn apply_with_quantity_candidate<T>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn finish(
namespace Fastpq.Security.CapturePermit
open CaptureLedger (Observation World plan observe)
open CaptureBatch (Batch added before checks terminal arithmetic)
open CaptureStamp (Saved aligned extend start)
open EffectContext (Context)
open FundedTape (Tape)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

theorem ports (t : Tape) : (plan t).length ≤ 2*t.length := by
  induction t with
  | nil => exact Nat.zero_le _
  | cons e t ih =>
    have few : (CaptureLedger.visit e.op).length ≤ 2 := by
      cases e.op <;> simp only [CaptureLedger.visit]
      all_goals try split
      all_goals simp
    change (CaptureLedger.visit e.op ++ plan t).length ≤ _
    rw [List.length_append,List.length_cons]
    omega

theorem length {mode rows rs} (ok : RemovalOrder.ordering mode rows = some rs) :
    rs.length = rows.length := by
  rcases mode with _ | ⟨k,a⟩
  · cases ok; rfl
  · obtain ⟨_,_,rfl,rfl⟩ := RemovalOrder.ordering_iff.mp ok
    rfl

variable {c : Context} {s next : Saved} {b : Batch} {v : World} {rs : List CaptureLedger.Row}

theorem limit (prior : aligned c s) (order : RemovalOrder.ordering b.removal (plan (added s b)) = some rs)
    (more : extend s b.source v = some next) : rs.length ≤ 2*(2^32-1) := by
  obtain ⟨ok,_,_,eq,_⟩ := CaptureStamp.appended prior more
  have fit := (CaptureStamp.size ok).2.2
  change next.effects = s.effects ++ added s b at eq
  rw [eq,List.length_append] at fit
  rw [length order]
  have := ports (added s b)
  omega

def input (c : Context) (s next : Saved) (b : Batch) (rs : List CaptureLedger.Row) (obs : List Observation) :
    Option CaptureScope.Input := do
  let (cursor,tag) ← PermitExecution.execute rs obs
  let post := checks s b next.ledger
  let tape := terminal next.effects && next.effects.all (fun e => arithmetic e.op)
  return CaptureStamp.bind c s next {b.scope with
    completedPlan := true,
    permitsComplete := decide (tag = .ok),appliedPorts := cursor.consumed,
    postMatches := post,tapeMatches := tape}

theorem input_eq (obs : List Observation) (few : rs.length ≤ 2*(2^32-1)) :
    input c s next b rs obs = some (CaptureBatch.staged c s next b rs obs) := by
  have eq : ∀ e, decide (PermitMir.status e = .ok) = e.isNone := by
    intro e; cases e <;> rfl
  unfold input
  rw [PermitExecution.agree few,PermitMir.simulation (by omega) (Nat.zero_le _)]
  simp only [bind,Option.bind,PermitMir.finished rs,eq]
  rfl

def attempt (c : Context) (s : Saved) (b : Batch) : Option Saved := do
  let xs := added s b
  if !(xs.all (before b s.ledger)) then none else
    let rs ← RemovalOrder.ordering b.removal (plan xs)
    let (obs,v) ← observe s.ledger b.actions
    let next ← extend s b.source v
    let checked ← input c s next b rs obs
    if CaptureScope.accepted checked then some next else none

theorem attempt_eq (prior : aligned c s) (b : Batch) :
    attempt c s b = CaptureBatch.apply c s b := by
  unfold attempt CaptureBatch.apply
  dsimp only
  cases order : RemovalOrder.ordering b.removal (plan (added s b)) with
  | none => rfl
  | some rs =>
    cases seen : observe s.ledger b.actions with
    | none => rfl
    | some pair =>
      obtain ⟨obs,w⟩ := pair
      simp only [bind,Option.bind]
      cases more : extend s b.source w with
      | none => rfl
      | some z =>
        have eq := input_eq (c := c) (s := s) (next := z) (b := b) obs (limit prior order more)
        simp only [eq]

theorem maintained (prior : aligned c s) (ok : CaptureBatch.apply c s b = some next) :
    aligned c next := by
  simp only [CaptureBatch.apply] at ok
  split at ok
  · contradiction
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨_,_⟩,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,more,last⟩ := Option.bind_eq_some_iff.mp ok
  split at last
  · cases last
    exact (CaptureStamp.appended prior more).1
  · contradiction

def execute (c : Context) (s : Saved) : List Batch → Option Saved
  | [] => some s
  | b::bs => (attempt c s b).bind fun m => execute c m bs

theorem equivalence (prior : aligned c s) (bs : List Batch) :
    execute c s bs = CaptureArchive.drive c s bs := by
  induction bs generalizing s with
  | nil => rfl
  | cons b bs ih =>
    rw [execute,CaptureArchive.drive,attempt_eq prior]
    cases app : CaptureBatch.apply c s b with
    | none => rfl
    | some m => exact ih (maintained prior app)

theorem snapshot {α : Type} {view : α → World} (p : CaptureArchive.Snapshot α view) :
    execute p.context (start p.context (view p.initial) p.explicitEmpty) p.batches =
      some p.finalState := by
  rw [equivalence (CaptureStamp.empty _ _ _)]
  exact p.passed

end Fastpq.Security.CapturePermit
