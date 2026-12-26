import Fastpq.Security.RawExecution

/-! Sequential composition of the single-execution privacy result. The
history, workspace and distribution of auxiliary coins can change at
every request. Empty transcripts are covered separately. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.RawExecution
open Std Lean.Grind Hybrid RawExperiment RawTargets MaskLawEndpoint
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {t m : Nat} {e : HybridExample.Embedding R}

structure Step (e : HybridExample.Embedding R) (B K : Type)
    [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (t : Nat) where
  History : Type
  Aux : Type
  State : Type
  request : Request B K R History
  witness : Witness request
  batch : Fin batchCount → Batch R request.m t
  read : Fin t → ReadStep R B K
  extra : Law R Aux
  run : Run History Aux State K
  execution : Realizes e request witness batch read extra run

def Step.localStep (s : Step e B K t) : RawSequence.RequestStep e B K t :=
  ⟨s.History,s.request,s.witness,s.batch,s.read,s.execution.consistent⟩

theorem sequential (game : Nat → R) (step : Fin m → Step e B K t)
    (before : ∀ i : Fin m, game i.val = actual e (step i).request (step i).extra (step i).run t)
    (after : ∀ i : Fin m, game (i.val+1) = simulated e (step i).request)
    {u v : R} (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let budget := (m:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ game 0 - game m ∧ game 0 - game m ≤ 1) ∧
    (-budget ≤ game 0 - game m ∧ game 0 - game m ≤ budget) := by
  by_cases pos : 0 < m
  · refine RawSequence.sequential e pos game (fun i => (step i).localStep)
      (fun i => ?_) after hu hu' hv hv'
    exact (before i).trans (step i).execution.start_eq.symm
  have empty : m = 0 := by omega
  subst m
  simp only [Semiring.natCast_zero,Semiring.zero_mul]
  grind

end
end Fastpq.Security.RawExecution
