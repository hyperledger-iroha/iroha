import Fastpq.Security.DeepEndToEnd

/-! Classical adaptive experiments using the same typed verifier log as
the quantum theorem. A submission contains a proof and the calls performed
to verify it, including repeats. The win predicate runs the translated
verifier. The correspondence proof is separate from the event. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(

namespace Fastpq.Security.ReceiptGame
open Lean.Grind FixedAirInputs Oracle OracleStep DeepReader VerifierSchedule
open QuerySampler (modulus)
open DeepEndToEnd (verifyAttempt Logged)
open scoped Classical
noncomputable section

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] (v : Verifier.Profile B K) (keys : Keys) (dec : Decoders B K)
  (pub : Nat → PublicData K)

/-- This is the interface to one implementation of the verifier. Its
responses depend on previously queried cells. New verifier calls must
be made through the same player before submission. -/
structure Host where
  attempt : Nat → Table → VerifierLog.Attempt K
  calls : Nat → Table → Table
  submitted : ∀ w d, calls w d ⊆ d
  typed : ∀ w d, Typed d → ∀ q, verifyAttempt (attempt w d) (calls w d) = some q →
    Logged v keys dec pub (attempt w d) q (calls w d)

inductive Player : Nat → Type where
  | finish {t} (w : Nat) : Player t
  | read {t} (addr : Address) (next : Nat → Player t) : Player (t+1)

variable (host : Host v keys dec pub)

def wins (w : Nat) (d : Table) : Prop :=
  ¬ Compiled.Satisfiable v.m (pub (host.attempt w d).context) ∧
    (verifyAttempt (host.attempt w d) (host.calls w d)).isSome

def run : {t : Nat} → Player t → Table → Game.Tree Nat
  | _, .finish w, d => .stop (decide (wins v keys dec pub host w d))
  | _, .read a next, d =>
    if h : a ∈ d.map Prod.fst then
      run (next (Classical.choose (List.mem_map.mp h)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => run (next y) ((a,y)::d))

omit [IsCharP K modulus] in
private theorem weaken {f : Interpreter alphabet} {t d tree}
    (h : Verifier.Classical v f t d tree) : Verifier.Classical v f (t+1) d tree := by
  induction h with
  | finish ok => exact .finish ok
  | read a pos fresh _ ih => exact .read a pos fresh ih

theorem legal {t : Nat} (p : Player t) {d : Table} (hd : Typed d) :
    Verifier.Classical v (interpret (DeepReplay.policy
      (DeepClassical.scripts v (reader keys dec) pub))) t d (run v keys dec pub host p d) := by
  induction p generalizing d with
  | finish w =>
    rw [run]
    apply Verifier.Classical.finish
    intro win
    obtain ⟨bad,accepted⟩ := _root_.of_decide_eq_true win
    obtain ⟨q,hq⟩ := Option.isSome_iff_exists.mp accepted
    exact DeepEndToEnd.trace v keys dec pub hd (host.submitted w d) bad hq (host.typed w d hd q hq)
  | read a next ih =>
    rw [run]
    split
    · exact weaken v (ih _ hd)
    · next fresh =>
      apply Verifier.Classical.read a (DeepClassical.positive a) fresh
      intro y hy
      apply ih
      intro z hz
      rcases List.mem_cons.mp hz with rfl|hz
      · exact hy
      · exact hd _ hz

theorem soundness {t} (p : Player t) :
    Game.prob (run v keys dec pub host p []) ≤ min 1 ((t:Rat)*delta Game.costs.sum t) :=
  Verifier.classical v (legal v keys dec pub host p (by simp [Typed]))

theorem example_bound (p : Player (2^40)) :
    Game.prob (run v keys dec pub host p []) < 1/2^157 :=
  Verifier.classical_example v (legal v keys dec pub host p (by simp [Typed]))

end
end Fastpq.Security.ReceiptGame
