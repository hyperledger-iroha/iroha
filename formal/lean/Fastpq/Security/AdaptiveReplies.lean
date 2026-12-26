import Fastpq.Security.RequestIteration

/-! Adaptive replies as transitions of a finite experiment. The public
interface and the current history determine the simulator's next state.
The real transition runs all batches and reads on a single sample.
Future requests are selected from the resulting history. Neither a list
of intermediate probabilities nor equalities between them is supplied. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.AdaptiveReplies
open Std Lean.Grind Hybrid RawExperiment RawExecution MaskLawSchedule
open RequestIteration (Score Good iterate)
open QuerySampler (modulus)
open OpeningPrivacy (Map)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R B K H : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- The public data for a request can depend on all earlier responses.
The branch label accounts for additional random choices before the draw. -/
structure Public (B K R H : Type) [Field B] [Field K] [CommRing R] [LE R] where
  Index : Type
  prior : Law R Index
  m : Map B K
  sizes : FieldSizes B K
  distinct : sizes.extension.Nodup
  generator : K
  root : generator^4 = 7
  statement : Index → FixedAirInputs.PublicData K
  respond : Index → Raw → Answer K → H
  abort : Index × Raw → Bool → H

def request (p : Public B K R H) (score : Score R H) :
    MaskLawEndpoint.Request B K R p.Index where
  prior := p.prior
  m := p.m
  sizes := p.sizes
  distinct := p.distinct
  generator := p.generator
  root := p.root
  statement := p.statement
  observe i tape a := score.f (p.respond i tape a)
  valid _ _ _ := score.valid _
  abort x b := score.f (p.abort x b)
  bounded _ _ := score.valid _

def deliver (p : Public B K R H) (x : p.Index × Raw) (sim : Bool) (o : Observation K) : H :=
  o.2.elim (p.abort x sim) (p.respond x.1 o.1)

def simulatedReport (p : Public B K R H) (x : p.Index × Raw) : Observation K :=
  MaskLawSchedule.run p.generator (simulator p.m (p.statement x.1)) x.2

/-- No trace, program or auxiliary randomness is passed to this step. -/
def simulated (e : HybridExample.Embedding R) (p : H → Public B K R H) : RequestIteration.Step R H where
  sample h := (p h).Index × Raw
  law h := product (p h).prior (draws e)
  next h x := deliver (p h) x true (simulatedReport (p h) x)

structure Producer (p : Public B K R H) (t : Nat) where
  Aux : Type
  State : Type
  extra : Law R Aux
  run : Run p.Index Aux State K

def report {p : Public B K R H} {t : Nat} (z : Producer p t) (u : Sample p.Index z.Aux) :=
  z.run.report u (suffix z.run.reads 0 t u
    (suffix z.run.swaps 0 batchCount u (z.run.initial u)))

variable (e : HybridExample.Embedding R) {t : Nat} (p : H → Public B K R H)
  (z : ∀ h, Producer (p h) t)

def actual : RequestIteration.Step R H where
  sample h := Sample (p h).Index (z h).Aux
  law h := product (product (p h).prior (draws e)) (z h).extra
  next h u := deliver (p h) u.1 false (report (z h) u)

/-- A circuit factorization for each possible continuation test. The
real response must agree with the sampler on the occurrence of abort.
This condition can be proved before observing any response value. -/
structure Certified : Prop where
  sampling : ∀ h u, (report (z h) u).2.isSome = SimulatorLaw.check blocks u.1.2
  implementation : ∀ h (score : Score R H),
    ∃ w b r, Nonempty (Realizes e (request (p h) score) w b
      (r : Fin t → ReadStep R B K) (z h).extra (z h).run)

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem delivery (q : Public B K R H) (score : Score R H) (x : q.Index × Raw)
    (sim : Bool) (o : Observation K) (ok : o.2.isSome = SimulatorLaw.check blocks x.2) :
    score.f (deliver q x sim o) = MaskLawEndpoint.success (request q score) x.1 o +
      MaskLawEndpoint.rejection (request q score) sim x := by
  unfold deliver MaskLawEndpoint.success MaskLawEndpoint.rejection failed
  rw [← ok]
  cases o.2 <;> simp only [Option.isSome_none,Option.isSome_some,Option.elim_none,
    Option.elim_some,Bool.not_false,Bool.not_true,if_true,Bool.false_eq_true,if_false,
    AddCommMonoid.zero_add,Semiring.add_zero] <;> rfl

theorem actual_score (ok : Certified e p z) (score : Score R H) (h : H) :
    ((actual e p z).apply score).f h =
      RawExecution.actual e (request (p h) score) (z h).extra (z h).run t := by
  apply congrArg (product (product (p h).prior (draws e)) (z h).extra).avg
  funext u
  exact delivery (p h) score u.1 false (report (z h) u) (ok.sampling h u)

omit [IsCharP K modulus] [DecidableEq B] in
theorem simulated_score (score : Score R H) (h : H) :
    ((simulated e p).apply score).f h = MaskLawEndpoint.simulated e (request (p h) score) := by
  apply congrArg (product (p h).prior (draws e)).avg
  funext x
  exact delivery (p h) score x true (simulatedReport (p h) x)
    (run_success (p h).generator (simulator (p h).m ((p h).statement x.1)) x.2)

theorem good (ok : Certified e p z) {u v : R}
    (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    Good (272*u + 2*(t:R)*v + e.f HybridAbort.failure) (actual e p z) (simulated e p) := by
  intro score h
  obtain ⟨w,b,r,⟨proof⟩⟩ := ok.implementation h score
  rw [actual_score e p z ok,simulated_score,← proof.start_eq]
  exact (RawSequence.switch _ _ _ _ _ proof.consistent).reply.bound hu hu' hv hv'

/-- The schedule can change the request and the state spaces at every
step. The second experiment is determined entirely by the public schedule. -/
theorem sequential {I : Type} (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) t)
    (ok : ∀ i ∈ schedule, Certified e (plans i) (runs i))
    (score : Score R H) (h : H) {u v : R}
    (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let diff := (iterate (schedule.map (fun i => actual e (plans i) (runs i))) score).f h -
      (iterate (schedule.map (fun i => simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  RequestIteration.composed_map schedule (fun i => actual e (plans i) (runs i))
    (fun i => simulated e (plans i)) (fun i hi =>
      good e _ _ (ok i hi) hu hu' hv hv') score h

theorem one_request (runs : ∀ h, Producer (p h) (2^40))
    (ok : Certified e p runs) (score : Score R H) (h : H) :
    let diff := ((actual e p runs).apply score).f h - ((simulated e p).apply score).f h
    (-e.f (1/2^72) < diff ∧ diff < e.f (1/2^72)) := by
  obtain ⟨w,b,r,⟨proof⟩⟩ := ok.implementation h score
  rw [actual_score e p runs ok,simulated_score]
  exact RawExecution.one_request proof

/-- At the example query budget, include every scheduled retry in the
length. With no requests the two iterates reduce to the same test. -/
theorem example_bound {I : Type} (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) (2^40))
    (ok : ∀ i ∈ schedule, Certified e (plans i) (runs i))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => actual e (plans i) (runs i))) score).f h -
      (iterate (schedule.map (fun i => simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) := by
  apply RequestIteration.composed_map schedule (fun i => actual e (plans i) (runs i))
    (fun i => simulated e (plans i)) _ score h
  intro i hi post x
  have result := one_request e _ _ (ok i hi) post x
  exact ⟨le_of_lt result.1,le_of_lt result.2⟩

end
end Fastpq.Security.AdaptiveReplies
