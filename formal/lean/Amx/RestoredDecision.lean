import Amx.DecisionCoverage
import Amx.DecisionContext

/-! Connect the restore scan to delayed settlement. The participant validates
epoch order and live succession separately. Historical authentication comes
from enclosing State or replay of the original handoffs. -/

-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::pub fn validate(&self)
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn covers_decision_intervals(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_record_with_contexts(

namespace Amx.RestoredDecision
open Iroha Iroha.Isi.Amx Amx.DecisionContext Amx.DecisionCoverage

def epochs (p : Participant) := p.contexts ++ p.tracker.previous.toList ++ [p.tracker.current]

/-- The structural checks that precede the interval scan. The live range may
comprise two epochs. In that case their height ranges meet at the handoff. -/
structure Shape (c : Crypto) (p : Participant) : Prop where
  ranges : Ordered p.contexts (liveStart p.tracker) p.tracker.current.last
  numbers : (epochs p).Pairwise (fun a b => a.number < b.number)
  tracker : p.tracker.valid c = true
  previous : ∀ e, p.tracker.previous = some e → e.first ≤ e.last
  deadlines : ∀ x ∈ p.prepared, x.begunAt < x.deadline ∧ x.deadline ≤ u64Max

private theorem member {p : Participant} {e : Epoch} : e ∈ epochs p ↔ Available p e := by
  simp only [epochs, List.mem_append, List.mem_singleton, Available]
  cases p.tracker.previous <;> simp [eq_comm, or_comm, or_left_comm]

private theorem compare (xs : List Epoch) (ordered : xs.Pairwise (fun a b => a.number < b.number))
    {a b : Epoch} (ha : a ∈ xs) (hb : b ∈ xs) :
    a = b ∨ a.number < b.number ∨ b.number < a.number := by
  induction xs with
  | nil => simp at ha
  | cons e es ih =>
    obtain ⟨before, tail⟩ := List.pairwise_cons.mp ordered
    rcases List.mem_cons.mp ha with headA | tailA
    · subst a
      rcases List.mem_cons.mp hb with headB | tailB
      · exact .inl headB.symm
      · exact .inr (.inl (before b tailB))
    · rcases List.mem_cons.mp hb with headB | tailB
      · subst b
        exact .inr (.inr (before a tailA))
      · exact ih tail tailA tailB

private theorem known {c : Crypto} {p : Participant} (shape : Shape c p) {e : Epoch} (present : Available p e) :
    Known p e := by
  have mem := member.mpr present
  refine ⟨present, ?_, ?_⟩
  · intro a ha same
    rcases compare _ shape.numbers (member.mpr ha) mem with eq | lt | gt
    · exact eq
    · omega
    · omega
  · have last := (List.pairwise_append.mp shape.numbers).2.2
    rcases List.mem_append.mp mem with h | h
    · exact Nat.le_of_lt (last e h _ (List.mem_singleton.mpr rfl))
    · exact Nat.le_of_eq (congrArg Epoch.number (List.mem_singleton.mp h))

/-- A successful restore supplies an actual committee for each decision
height already within the authenticated tip, including an archived island
separated by a gap from the live tracker. -/
theorem covered_context {c : Crypto} {p : Participant} (shape : Shape c p) (ok : validate p = true)
    {x : PEntry} (mem : x ∈ p.prepared) (yes : x.open = true) (height : Nat)
    (begun : x.begunAt ≤ height) (due : height ≤ x.deadline + 1)
    (seen : height ≤ p.tracker.current.last) :
    ∃ e, Known p e ∧ e.first ≤ height ∧ height ≤ e.last := by
  have all := (validate_iff shape.tracker shape.previous shape.ranges shape.deadlines).mp ok x mem yes
  have limit := shape.ranges.bounds.2
  obtain ⟨e, present, lo, hi⟩ := all.2 height begun (by unfold finish; omega)
  exact ⟨e, known shape present, lo, hi⟩

/-- Restore and handoff together. For an in-range decision about an open Yes,
restore supplies a covering committee whose certified inclusion will still
verify after any number of observations and consecutive handoffs. -/
theorem restored_delayed_decision (c : Crypto) {p q : Participant} (shape : Shape c p) (ok : validate p = true)
    {x : PEntry} {proof : RecordProof} {d : Decision} (hist : History p q)
    (found : p.entry d.tx = some x) (yes : x.open = true) (record : proof.record = .decision d)
    (interval : inObligation x d.outcome proof.block = true)
    (seen : proof.block.height ≤ p.tracker.current.last) :
    ∃ e, Known p e ∧ e.first ≤ proof.block.height ∧ proof.block.height ≤ e.last ∧
      q.tracker.context q.contexts e.number = some e ∧
      (proof.block.epoch = e.number →
       c.certified p.tracker.inst p.tracker.global e proof.block = true →
       c.included proof.block (.decision d) = true →
       q.tracker.verifyRecord c (keptFor q d.tx) proof = true) := by
  have bounds := interval
  simp only [inObligation, Bool.and_eq_true, decide_eq_true_eq] at bounds
  have due : proof.block.height ≤ x.deadline + 1 := by
    have h := bounds.1.1.2
    split at h <;> omega
  obtain ⟨e, k, lo, hi⟩ := covered_context shape ok (List.mem_of_find?_eq_some found) yes
    proof.block.height bounds.1.1.1 due seen
  have later := entry_context_survives hist k found yes (Nat.le_trans bounds.1.1.1 hi) (Nat.le_trans lo due)
  exact ⟨e, k, lo, hi, DecisionContext.lookup later.1, fun number => delayed_decision_verifies c hist k found yes record number
    ⟨lo,hi⟩ interval⟩

end Amx.RestoredDecision
