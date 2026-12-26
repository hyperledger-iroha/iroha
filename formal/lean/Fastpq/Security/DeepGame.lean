import Fastpq.Security.DeepEndToEnd

/-! Adaptive classical verification with the same logged q77 attempts
as the quantum game. The player supplies a proof and its verifier log
after learning the table. New queries consume one independent draw.
Repeated queries reuse an answer and consume one unit of the budget. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(

namespace Fastpq.Security.DeepEndToEnd
open Std Lean.Grind FixedAirInputs Oracle OracleStep DeepReader
open VerifierSchedule (alphabet Typed interpret)
open QuerySampler (modulus)
open VerifierLog (Attempt)
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] (v : Verifier.Profile B K) (keys : Keys) (dec : Decoders B K)
  (pub : Nat → PublicData K)

inductive Player (K : Type) : Nat → Type
  | submit {t} (attempt : Attempt K) (calls : Table) : Player K t
  | read {t} (a : Address) (next : Nat → Player K t) : Player K (t+1)

def answer (a : Address) (d : Table) (hit : a ∈ d.map Prod.fst) :=
  (Classical.choose (List.mem_map.mp hit)).2

/-- The measured event uses the verifier return value and falsity of
the public claim. The payload correspondence is a separate property. -/
def game : {t : Nat} → Player K t → Table → Game.Tree Nat
  | _, .submit s log, _ => .stop (decide
      (¬ Compiled.Satisfiable v.m (pub s.context) ∧ (verifyAttempt s log).isSome = true))
  | _, .read a next, d =>
    if h : a ∈ d.map Prod.fst then game (next (answer a d h)) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => game (next y) ((a,y)::d))

/-- Along reachable branches the actual verifier calls have already
been counted. A failed check needs no successful opening equations. -/
def Corresponds : {t : Nat} → Player K t → Table → Prop
  | _, .submit s log, d => ∀ q, verifyAttempt s log = some q →
      log ⊆ d ∧ Logged v keys dec pub s q log
  | _, .read a next, d =>
    if h : a ∈ d.map Prod.fst then Corresponds (next (answer a d h)) d
    else ∀ y ∈ alphabet.values a, Corresponds (next y) ((a,y)::d)

omit [IsCharP K modulus] in
private theorem weaken {f : Interpreter alphabet} {t d tree}
    (h : Verifier.Classical v f t d tree) : Verifier.Classical v f (t+1) d tree := by
  induction h with
  | finish ok => exact .finish ok
  | read a pos fresh _ ih => exact .read a pos fresh ih

theorem legal {t : Nat} {d : Table} {p : Player K t}
    (typed : Typed d) (run : Corresponds v keys dec pub p d) :
    Verifier.Classical v
      (interpret (DeepReplay.policy (DeepClassical.scripts v (reader keys dec) pub)))
      t d (game v pub p d) := by
  induction p generalizing d with
  | submit s log =>
    rw [Corresponds] at run
    rw [game]
    apply Verifier.Classical.finish
    intro event
    obtain ⟨bad,hit⟩ := _root_.of_decide_eq_true event
    obtain ⟨q,ok⟩ := Option.isSome_iff_exists.mp hit
    obtain ⟨sub,info⟩ := run q ok
    exact trace v keys dec pub typed sub bad ok info
  | read a next ih =>
    rw [Corresponds] at run
    rw [game]
    by_cases h : a ∈ d.map Prod.fst
    · rw [dif_pos h] at run ⊢
      exact weaken v (ih _ typed run)
    · rw [dif_neg h] at run ⊢
      apply Verifier.Classical.read a (DeepClassical.positive a) h
      intro y hy
      refine ih y ?_ (run y hy)
      intro z hz
      rcases List.mem_cons.mp hz with rfl|old
      · exact hy
      · exact typed z old

theorem classical {t : Nat} (p : Player K t)
    (run : Corresponds v keys dec pub p []) :
    Game.prob (game v pub p []) ≤ min 1 ((t:Rat)*delta Game.costs.sum t) :=
  Verifier.classical v (legal v keys dec pub (by simp [Typed]) run)

theorem classical_example (p : Player K (2^40))
    (run : Corresponds v keys dec pub p []) :
    Game.prob (game v pub p []) < 1/2^157 :=
  Verifier.classical_example v (legal v keys dec pub (by simp [Typed]) run)

end
end Fastpq.Security.DeepEndToEnd
