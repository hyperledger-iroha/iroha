import Fastpq.Security.AdaptiveReplies
import Fastpq.Security.BooleanTests

/-! It suffices to realize each local experiment for a Boolean test of
the next history. Sampling is checked only on supported draws. The final
observer may still randomize its decision, and any adaptive future replies
may contribute a fractional conditional acceptance probability. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.AdaptiveReplies
open Std Lean.Grind Hybrid RawExperiment
open RequestIteration (Score Good iterate)
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R H I B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

def decision (R : Type) [CommRing R] [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R]
    [OrderedRing R] (test : H → Bool) : Score R H where
  f h := mark R (test h)
  valid h := by unfold mark; split <;> grind

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem expectation (d : Law R I) (f g : I → R)
    (eq : ∀ x ∈ d.atoms, f x = g x) : d.avg f = d.avg g := by
  have step (xs : List I) (sub : xs ⊆ d.atoms) :
      total xs (fun x => d.w x*f x) = total xs (fun x => d.w x*g x) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [total,total,eq x (sub (.head _)),ih (fun _ h => sub (.tail _ h))]
  exact step d.atoms (fun _ h => h)

variable (e : HybridExample.Embedding R) {t : Nat} (p : H → Public B K R H)
  (z : ∀ h, Producer (p h) t)

/-- Each history has a single witness, chosen before the decision test.
The producer and auxiliary law are likewise shared across all tests. -/
structure Tested : Prop where
  sampling : ∀ h, ∀ u ∈ ((actual e p z).law h).atoms,
    (report (z h) u).2.isSome = SimulatorLaw.check blocks u.1.2
  implementation : ∀ h, ∃ w : ∀ i, FixedAirInputs.Witness (p h).m ((p h).statement i),
    ∀ test : H → Bool, ∃ b r,
      Nonempty (RawExecution.Realizes e (request (p h) (decision R test)) w b
        (r : Fin t → ReadStep R B K) (z h).extra (z h).run)

theorem supported (ok : Tested e p z) (post : Score R H) (h : H) :
    ((actual e p z).apply post).f h =
      RawExecution.actual e (request (p h) post) (z h).extra (z h).run t := by
  apply expectation (product (product (p h).prior (draws e)) (z h).extra)
  intro u hu
  let o := report (z h) u
  change post.f (deliver (p h) u.1 false o) =
    MaskLawEndpoint.success (request (p h) post) u.1.1 o +
      MaskLawEndpoint.rejection (request (p h) post) false u.1
  have same : o.2.isSome = SimulatorLaw.check blocks u.1.2 := ok.sampling h u hu
  unfold deliver MaskLawEndpoint.success MaskLawEndpoint.rejection failed
  rw [← same]
  cases o.2 <;> simp only [Option.isSome_none,Option.isSome_some,Option.elim_none,
    Option.elim_some,Bool.not_false,Bool.not_true,if_true,Bool.false_eq_true,if_false,
    AddCommMonoid.zero_add,Semiring.add_zero] <;> rfl

theorem local_test (runs : ∀ h, Producer (p h) (2^40))
    (ok : Tested e p runs) (test : H → Bool) (h : H) :
    let score := decision R test
    let diff := ((actual e p runs).apply score).f h - ((simulated e p).apply score).f h
    (-e.f (1/2^72) < diff ∧ diff < e.f (1/2^72)) := by
  obtain ⟨w,hw⟩ := ok.implementation h
  obtain ⟨b,r,⟨proof⟩⟩ := hw test
  dsimp only
  rw [supported e p runs ok,simulated_score]
  exact RawExecution.one_request proof

/-- Optimize the sign of the output-mass difference over histories.
This step costs no factor of two and needs no independent randomness
to implement a fractional test as a quantum measurement. -/
theorem tested_good (ok : Tested e p z) {u v : R}
    (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    Good (272*u + 2*(t:R)*v + e.f HybridAbort.failure) (actual e p z) (simulated e p) := by
  apply BooleanTests.good
  intro h test
  let score := decision R test
  change -_ ≤ ((actual e p z).apply score).f h - ((simulated e p).apply score).f h ∧
    ((actual e p z).apply score).f h - ((simulated e p).apply score).f h ≤ _
  obtain ⟨w,hw⟩ := ok.implementation h
  obtain ⟨b,r,⟨proof⟩⟩ := hw test
  rw [supported e p z ok,simulated_score,← proof.start_eq]
  exact (RawSequence.switch _ _ _ _ _ proof.consistent).reply.bound hu hu' hv hv'

/-- The schedule can change the request and the state spaces at every
step. The second experiment is determined entirely by the public schedule. -/
theorem tested_sequential {I : Type} (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) t)
    (ok : ∀ i ∈ schedule, Tested e (plans i) (runs i))
    (score : Score R H) (h : H) {u v : R}
    (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let diff := (iterate (schedule.map (fun i => actual e (plans i) (runs i))) score).f h -
      (iterate (schedule.map (fun i => simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  RequestIteration.composed_map schedule (fun i => actual e (plans i) (runs i))
    (fun i => simulated e (plans i)) (fun i hi =>
      tested_good e _ _ (ok i hi) hu hu' hv hv') score h

/-- At the example query budget, include every scheduled retry in the
length. With no requests the two iterates reduce to the same test. -/
theorem tested_example {I : Type} (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) (2^40))
    (ok : ∀ i ∈ schedule, Tested e (plans i) (runs i))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => actual e (plans i) (runs i))) score).f h -
      (iterate (schedule.map (fun i => simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) := by
  apply RequestIteration.composed_map schedule (fun i => actual e (plans i) (runs i))
    (fun i => simulated e (plans i)) _ score h
  intro i hi
  apply BooleanTests.good
  intro x test
  have result := local_test e _ _ (ok i hi) test x
  exact ⟨le_of_lt result.1,le_of_lt result.2⟩

end
end Fastpq.Security.AdaptiveReplies
