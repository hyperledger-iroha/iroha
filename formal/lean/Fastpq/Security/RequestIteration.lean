import Fastpq.Security.ExecutionSequence

/-! Adaptive composition over finite laws. Steps can use different
sample spaces at every history and on either side of a comparison.
A continuation gives its conditional acceptance probability. Averaging
it backwards through a common step preserves both its range and any
pointwise error bound. The proof needs no intermediate game values. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.RequestIteration
open Std Lean.Grind Hybrid
attribute [local instance] Semiring.natCast
noncomputable section

/-- A bounded terminal test or a conditional probability of a later one. -/
structure Score (R H : Type) [CommRing R] [LE R] where
  f : H → R
  valid : ∀ h, 0 ≤ f h ∧ f h ≤ 1

/-- A request may depend on the entire history. Its reply and retained
state determine the next history. -/
structure Step (R H : Type) [CommRing R] [LE R] where
  sample : H → Type
  law : ∀ h, Law R (sample h)
  next : ∀ h, sample h → H

variable {R H I : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

def Step.apply (s : Step R H) (score : Score R H) : Score R H where
  f h := (s.law h).avg (fun x => score.f (s.next h x))
  valid h := by
    have lo := (s.law h).mono (fun x => (score.valid (s.next h x)).1)
    have hi := (s.law h).mono (fun x => (score.valid (s.next h x)).2)
    rw [Law.const] at lo hi
    exact ⟨lo,hi⟩

/-- The first request sees the initial history. Its continuation already
averages all the later adaptive choices. -/
def iterate : List (Step R H) → Score R H → Score R H
  | [], score => score
  | s::tail, score => s.apply (iterate tail score)

theorem iterate_append (xs ys : List (Step R H)) (score : Score R H) :
    iterate (xs ++ ys) score = iterate xs (iterate ys score) := by
  induction xs with
  | nil => rfl
  | cons s xs ih => rw [List.cons_append,iterate,iterate,ih]

/-- The single-request estimate must hold at each possible history for
every bounded continuation, including any adaptive suffix. -/
def Good (budget : R) (real sim : Step R H) : Prop :=
  ∀ score h, -budget ≤ (real.apply score).f h - (sim.apply score).f h ∧
    (real.apply score).f h - (sim.apply score).f h ≤ budget

/-- A common history-dependent step does not enlarge the maximum
difference between its two continuations. -/
theorem Step.nonexpansive (s : Step R H) {a b : Score R H} {bound : R}
    (close : ∀ h, -bound ≤ a.f h - b.f h ∧ a.f h - b.f h ≤ bound) (h : H) :
    -bound ≤ (s.apply a).f h - (s.apply b).f h ∧
      (s.apply a).f h - (s.apply b).f h ≤ bound := by
  let u := fun x => a.f (s.next h x)
  let v := fun x => b.f (s.next h x)
  have lower := (s.law h).mono (f := v) (g := fun i => u i + bound) (fun i => by
    have := (close (s.next h i)).1
    unfold u v
    grind)
  have upper := (s.law h).mono (f := u) (g := fun i => v i + bound) (fun i => by
    have := (close (s.next h i)).2
    unfold u v
    grind)
  rw [Law.add,Law.const] at lower upper
  change -bound ≤ (s.law h).avg u - (s.law h).avg v ∧
    (s.law h).avg u - (s.law h).avg v ≤ bound
  grind

variable {budget : R}

/-- There is no requirement that real and simulated replies have the
same support, or that histories reached by the two executions agree. -/
theorem composed (pairs : List (Step R H × Step R H))
    (good : ∀ pair ∈ pairs, Good budget pair.1 pair.2) (score : Score R H) (h : H) :
    let diff := (iterate (pairs.map Prod.fst) score).f h - (iterate (pairs.map Prod.snd) score).f h
    let cost := (pairs.length:R) * budget
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) := by
  constructor
  · have left := (iterate (pairs.map Prod.fst) score).valid h
    have right := (iterate (pairs.map Prod.snd) score).valid h
    grind
  · induction pairs generalizing h with
    | nil =>
      simp only [List.map_nil,iterate,List.length_nil,Semiring.natCast_zero,Semiring.zero_mul]
      grind
    | cons pair pairs ih =>
      have tail := ih (fun p hp => good p (.tail _ hp))
      have now := good pair (.head _) (iterate (pairs.map Prod.snd) score) h
      have later := pair.1.nonexpansive tail h
      simp only [List.map_cons,iterate,List.length_cons,Semiring.natCast_succ,
        Semiring.right_distrib,Semiring.one_mul]
      grind

/-- A concrete request type may carry the code, witness and state
transition of both executions. The estimate is required only for the
members of the given schedule. -/
theorem composed_map (requests : List I) (real sim : I → Step R H)
    (good : ∀ i ∈ requests, Good budget (real i) (sim i)) (score : Score R H) (h : H) :
    let diff := (iterate (requests.map real) score).f h - (iterate (requests.map sim) score).f h
    let cost := (requests.length:R) * budget
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) := by
  have bound := composed (budget := budget) (requests.map fun i => (real i,sim i))
    (by
      intro pair hp
      obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hp
      exact good i hi) score h
  simpa only [List.map_map,List.length_map,Function.comp_def] using bound

end
end Fastpq.Security.RequestIteration
