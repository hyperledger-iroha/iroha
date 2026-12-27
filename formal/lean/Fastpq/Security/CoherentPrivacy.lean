import Fastpq.Security.CoherentMapping
import Fastpq.Security.CoherentPhases

/-! Appendix C.5. Adaptive privacy for a coherent observer. The transition
law pairs each raw draw with its measured coordinate. Arbitrary events on
the next classical history are therefore covered by one family of gates.
There is no deterministic-per-sample outcome requirement. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations RawExecution RawExperiment QuerySampler
open MaskLawEndpoint (Request Witness)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R X I J B K H D : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {xs : List X} {q : Nat} {p : Request B K R I} {e : HybridExample.Embedding R}
  {g : Source p J H xs q} (ok : Verified e g) (test : H → Bool)

def Verified.batch (i : Fin batchCount) := (ok.batches test i).batch i

def Verified.read (i : Fin q) := (ok.reads test i).read i

theorem Verified.middle :
    RawSequence.middle e (request p g.machine q test) g.witness (ok.read test) =
    (g.samples e).avg (fun u => g.finish test u (g.startReads u)) := by
  have eq := switched_score e p g.witness g.machine q test
  unfold RawSequence.middle
  rw [← eq]
  exact position (ok.lateCut test) _ (Nat.zero_le _)

theorem Verified.consistent :
    RawSequence.Consistent e (request p g.machine q test) g.witness
      (ok.batch test) (ok.read test) := by
  constructor
  · rw [ok.middle test]
    exact joined (ok.earlyCut test)
  · rw [← switched_score e p g.witness g.machine q test]
    exact joined (ok.lateCut test)

theorem Verified.start :
    RawSequence.original e (request p g.machine q test) g.witness (ok.batch test) (ok.read test) =
      (actual e p g.witness g.machine q).avg
        (fun z => mark R (test (result g.machine (honest p g.witness) z))) := by
  unfold RawSequence.original
  rw [actual_score,ok.middle test]
  exact position (ok.earlyCut test) _ (Nat.zero_le _)

theorem one_request {g : Source p J H xs (2^40)} (ok : Verified e g) (test : H → Bool) :
    let diff := (actual e p g.witness g.machine (2^40)).avg
        (fun z => mark R (test (result g.machine (honest p g.witness) z))) -
      (simulated e p g.machine (2^40)).avg
        (fun z => mark R (test (result g.machine (simulation p) z)));
    -e.f (1/2^72) < diff ∧ diff < e.f (1/2^72) := by
  have bound := RawSequence.one_request e _ _ _ _ (ok.consistent test)
  rw [ok.start test,← simulated_score] at bound
  exact bound

open RequestIteration
variable (e : HybridExample.Embedding R) (plans : H → Request B K R I)
  (sources : ∀ h, Source (plans h) J H xs (2^40))

def realStep : Step R H where
  sample _ := Sample I J × X
  law h := actual e (plans h) (sources h).witness (sources h).machine (2^40)
  next h := result (sources h).machine (honest (plans h) (sources h).witness)

def simStep : Step R H where
  sample _ := Sample I J × X
  law h := simulated e (plans h) (sources h).machine (2^40)
  next h := result (sources h).machine (simulation (plans h))

theorem good (ok : ∀ h, Verified e (sources h)) :
    Good (e.f (1/2^72)) (realStep e plans sources) (simStep e plans sources) := by
  apply BooleanTests.good
  intro h event
  have bound := one_request (ok h) event
  exact ⟨le_of_lt bound.1,le_of_lt bound.2⟩

theorem sequential (schedule : List D) (plans : D → H → Request B K R I)
    (sources : ∀ d h, Source (plans d h) J H xs (2^40))
    (ok : ∀ d ∈ schedule, ∀ h, Verified e (sources d h))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun d => realStep e (plans d) (sources d))) score).f h -
      (iterate (schedule.map (fun d => simStep e (plans d) (sources d))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  composed_map schedule (fun d => realStep e (plans d) (sources d))
    (fun d => simStep e (plans d) (sources d)) (fun d hd => good e _ _ (ok d hd)) score h

end
end Fastpq.Security.Coherent
