import Fastpq.Security.DeepPaths

/-! Five causally ordered q77 FRI commitments and the final opening check.
The next prover word can depend on every earlier raw challenge, including
rejected limbs. No provider of a fold, path or degree certificate is needed.
The binding experiment fixes each committed word before the next draw. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepFolds
open Lean.Grind QueryPaths QueryPathsAlgebra DeepPaths DeepGeometry
open QuerySampler (modulus)
open DeepVerifier (decoded failed success)
noncomputable section
open scoped Classical
variable {K : Type} [Field K] [IsCharP K modulus]

/-- Raw challenge history, newest first. A strategy can stop at any
commitment. After the final scalar it supplies all 128 terminal cells.
Only the opening payload can depend on the query tape. -/
structure Plan (K : Type) where
  proceed : List (List Nat) → Bool
  word : List (List Nat) → K → K
  terminal : List (List Nat) → Nat → K
  openAt : List (List Nat) → List Nat → Nat → Opening K

def current (p : Plan K) (h : List (List Nat)) : List Stage → K → K
  | [] => last (p.terminal h)
  | _ :: _ => p.word h

theorem positive : 0 < (Sampling.rawTapes 93).length := by
  rw [Sampling.size]
  exact Nat.pow_pos (by decide)

def query (p : Plan K) (source : Nat → K) (h : List (List Nat)) (pre : Frames K)
    (raw : List Nat) : History :=
  .stop (verifyQ77 raw source (pre (p.openAt h raw)) (vector (p.terminal h)))

def run (g : K) (p : Plan K) (source : Nat → K) :
    List Stage → List (List Nat) → Frames K → History
  | [], h, pre =>
    if p.proceed h = true ∧ Algebra.Terminal.accepts (Geometry.terminalDomain K) (p.terminal h)
    then .read (Sampling.rawTapes 93) positive (query p source h pre)
    else .stop false
  | s :: ss, h, pre =>
    if p.proceed h then
      let draw := Tapes.scalar (Tapes.fp4 g)
      draw.ask (decoded draw fun raw β =>
        run g p source ss (raw :: h) (append pre s (p.word h) β))
    else .stop false

/-- Width and domain accounting for the fixed schedule. -/
inductive Schedule : List Stage → Nat → Nat → Nat → List Nat → Prop where
  | done : Schedule [] 65536 128 2 []
  | more (s : Stage) {ss b arities}
      (profile : Agreement.Profile s.width (b+1))
      (tail : Schedule ss (s.stride*s.arity) s.width (b+1) arities) :
      Schedule (s :: ss) s.stride (s.width*s.arity) (s.arity*(b+1)) (s.arity::arities)

def stages := [s₀,s₁,s₂,s₃,s₄]

theorem schedule : Schedule stages 1 8388608 131072 [16,16,8,8,4] :=
  .more s₀ (b := 8191) (by unfold Agreement.Profile; decide) <|
  .more s₁ (b := 511) (by unfold Agreement.Profile; decide) <|
  .more s₂ (b := 63) (by unfold Agreement.Profile; decide) <|
  .more s₃ (b := 7) (by unfold Agreement.Profile; decide) <|
  .more s₄ (b := 1) (by unfold Agreement.Profile; decide) .done

theorem folds (g : K) (p : Plan K) (source : Nat → K)
    {ss : List Stage} {stride n d : Nat} {arities : List Nat}
    (sched : Schedule ss stride n d arities)
    (h : List (List Nat)) {pre : Frames K} {t : Travel K} {pred : K → K}
    (reach : Reaches source pre stride n t pred) :
    Folds (Tapes.canonical 4 (Tapes.fp4 g)) (domain stride n)
      (t.check pred (current p h ss)) (current p h ss) d arities (run g p source ss h pre) := by
  induction sched generalizing h pre t pred with
  | done =>
    rw [run]
    split
    · next ok =>
      have deg := affine _ ok.2
      apply Folds.terminal deg.1 positive
      intro raw _ no
      unfold query
      cases e : verifyQ77 raw source (pre (p.openAt h raw)) (vector (p.terminal h)) with
      | false => rfl
      | true => exact absurd (accepted reach deg e) (by rw [current] at no; simp [no])
    · exact .reject
  | @more s ss b arities profile tail ih =>
    rw [run]
    split
    · let draw := Tapes.scalar (Tapes.fp4 g)
      refine Folds.fold (b := b) (fiber s) (output_distinct s) ?_
        (words_length s (p.word h)) (restricts s (p.word h)) draw
        (fun raw => current p (raw :: h) ss) (failed draw _) ?_
      · rw [DeepGeometry.length]
        exact profile
      · intro raw _ β e
        rw [success draw _ e]
        exact ih (raw :: h) (DeepPaths.advance s (p.word h) β reach)
    · exact .reject

end
end Fastpq.Security.DeepFolds
