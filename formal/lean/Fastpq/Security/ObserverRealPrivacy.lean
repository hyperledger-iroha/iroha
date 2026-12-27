import Fastpq.Security.ObserverRealCompiler

/-! Appendix C.5. The same compiled program works for every event on
the measured history. The endpoint is the Born distribution of the
global circuit. The source observer need supply neither a probability
comparison nor a family of commuting matrix diagrams. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

open RawExperiment QuerySampler RequestIteration
open MaskLawEndpoint (Request Witness)
attribute [local instance] Semiring.natCast

variable {R X I J B K H D : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {xs : List X} {q : Nat} {p : Request B K R I} {e : HybridExample.Embedding R}
  {r : Source p J H xs q} (test : H → Bool)

def Source.batches (r : Source p J H xs q) (test : H → Bool) (i : Fin batchCount) :=
  ((r.compile test).batches i).batch i

def Source.reads (r : Source p J H xs q) (test : H → Bool) (i : Fin q) :=
  ((r.compile test).reads i).read i

theorem Verified.middle (ok : Verified e r) :
    RawSequence.middle e (request p r.machine q test) r.witness (r.reads test) =
    (r.base.samples e).avg (fun u => r.base.finish test u (r.base.startReads u)) := by
  unfold RawSequence.middle
  rw [← switched_score e p r.witness r.machine q test]
  exact position (ok.lateCut test) _ (Nat.zero_le _)

theorem Verified.consistent (ok : Verified e r) :
    RawSequence.Consistent e (request p r.machine q test) r.witness
      (r.batches test) (r.reads test) := by
  constructor
  · rw [ok.middle test]
    exact joined (ok.earlyCut test)
  · rw [← switched_score e p r.witness r.machine q test]
    exact joined (ok.lateCut test)

theorem Verified.start (ok : Verified e r) :
    RawSequence.original e (request p r.machine q test) r.witness (r.batches test) (r.reads test) =
      (actual e p r.witness r.machine q).avg
        (fun z => mark R (test (result r.machine (honest p r.witness) z))) := by
  unfold RawSequence.original
  rw [actual_score,ok.middle test]
  exact position (ok.earlyCut test) _ (Nat.zero_le _)

theorem one_request {r : Source p J H xs (2^40)} (ok : Verified e r) (test : H → Bool) :
    let diff := (actual e p r.witness r.machine (2^40)).avg
        (fun z => mark R (test (result r.machine (honest p r.witness) z))) -
      (simulated e p r.machine (2^40)).avg
        (fun z => mark R (test (result r.machine (simulation p) z)));
    -e.f (1/2^72) < diff ∧ diff < e.f (1/2^72) := by
  have bound := RawSequence.one_request e _ _ _ _ (ok.consistent test)
  rw [ok.start test,← simulated_score] at bound
  exact bound

variable (e : HybridExample.Embedding R)

theorem good (plans : H → Request B K R I) (sources : ∀ h, Source (plans h) J H xs (2^40))
    (ok : ∀ h, Verified e (sources h)) :
    Good (e.f (1/2^72)) (realStep e plans (fun h => (sources h).base))
      (simStep e plans (fun h => (sources h).base)) := by
  apply BooleanTests.good
  intro h event
  have bound := one_request (ok h) event
  exact ⟨le_of_lt bound.1,le_of_lt bound.2⟩

theorem sequential (schedule : List D) (plans : D → H → Request B K R I)
    (sources : ∀ d h, Source (plans d h) J H xs (2^40))
    (ok : ∀ d ∈ schedule, ∀ h, Verified e (sources d h))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun d =>
      realStep e (plans d) (fun x => (sources d x).base))) score).f h -
      (iterate (schedule.map (fun d =>
      simStep e (plans d) (fun x => (sources d x).base))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  composed_map schedule (fun d => realStep e (plans d) (fun x => (sources d x).base))
    (fun d => simStep e (plans d) (fun x => (sources d x).base))
    (fun d hd => good e (plans d) (sources d) (ok d hd)) score h

end
end Fastpq.Security.ObserverReal
