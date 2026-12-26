import Fastpq.Security.PurifiedVerifier

/-! Measure the verifier work register alone once the classical log has
been copied by XOR from the table. The equality to the answer projection
is derived from the copying operation, with no scalar comparison or
support premise at the terminal state. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(

namespace Fastpq.Security.Purified
open Std Lean.Grind Hybrid Quantum Oracle Workspace CompressedRecord
open VerifierSchedule FixedAirInputs QuerySampler
noncomputable section
variable {R : Type} [CommRing R] {o : Alphabet} {logs : Nat → Log o} (dev : Device R o)

/-- The input of each branch is an arbitrary physical-table amplitude.
Keep the branch of the XOR copy matching the classical log, then change
back to compressed coordinates. -/
def Outcome.copied (b : Outcome R logs) : Outcome R logs :=
  let fs := b.fs dev
  { b with input := QueryRealization.packRecord fs (QueryRealization.copy fs b.input) }

def readWork (keep : Nat → Bool) (s : State R) :=
  total (s.filter (fun a => keep a.work)) weight

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem Outcome.copied_weight (b : Outcome R logs) :
    total ((b.copied dev).entries dev) weight = (b.copied dev).probability dev := by
  rw [entries,map_total]
  have h := (QueryRealization.copied_weight (b.fs dev) b.input (fun _ => false)).1.symm
  rw [QueryRealization.record_readout] at h
  exact h

theorem work_projection (bs : List (Outcome R logs)) (keep : Nat → Bool) :
    readWork keep (wires dev (bs.map (Outcome.copied dev))) =
      probability dev keep (bs.map (Outcome.copied dev)) := by
  unfold readWork wires probability
  induction bs with
  | nil => rfl
  | cons b bs ih =>
    rw [List.map_cons,List.flatMap_cons,List.filter_append,append_total,ih,List.filter_cons]
    have same (a : Entry R) (ha : a ∈ (b.copied dev).entries dev) :
        a.work = (b.copied dev).work := by
      obtain ⟨_,_,rfl⟩ := List.mem_map.mp ha
      rfl
    split
    next yes =>
      rw [List.filter_eq_self.mpr (fun a ha => by rw [same a ha]; exact yes),total,
        b.copied_weight dev]
    next no =>
      rw [List.filter_eq_nil_iff.mpr (fun a ha => by rw [same a ha]; simp_all),total]
      grind only

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K]

/-- Instantiation over the full verifier alphabet. The state after all
queries, including verifier reads, is supplied in the compressed basis
of the copied branches. The probability on the left is just the total
squared amplitude of work labels accepting a false claim. -/
theorem copied_example (v : Verifier.Profile B K) (policy : Policy)
    (attempts : Nat → Candidate K) (e : HybridExample.Embedding R)
    (h : R) (root : 2*h^2 = 1)
    {labels : Nat → Log alphabet} {bs : List (Outcome R labels)}
    (run : Circuit (q77 h root) (2^40) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))))
    (ok : ∀ z ∈ bs, Corresponds v policy attempts z) :
    readWork (event v attempts labels) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))) ≤
      e.f (1/2^114) := by
  rw [work_projection]
  apply quantum_example v policy attempts (q77 h root) e run
  intro z hz
  obtain ⟨b,hb,rfl⟩ := List.mem_map.mp hz
  exact ⟨(ok b hb).callbacks⟩

end
end Fastpq.Security.Purified
