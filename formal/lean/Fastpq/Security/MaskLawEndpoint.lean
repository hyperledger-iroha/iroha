import Fastpq.Security.MaskLawSchedule
import Fastpq.Security.RawExperiment

/-! Appendix C.5. Use one raw tape schedule per request after a finite
history. There is no second sampling of the private masks. On success, a
common continuation may inspect the history, public draws and algebraic
answers. On failure each endpoint may choose its own continuation. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.MaskLawEndpoint
open Std Lean.Grind Hybrid OpeningPrivacy QuerySampler FixedView MaskLawSchedule
open RawExperiment (Raw draws product failed)
noncomputable section

variable {R I B K : Type} [CommRing R]

private theorem mapped {X Y : Type} (xs : List X) (f : X → Y) (score : Y → R) :
    total xs (fun x => score (f x)) = total (xs.map f) score := by
  induction xs <;> simp only [List.map_nil,List.map_cons,total, *]

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- Public input, earlier history and observer. The source trace is a
separate parameter of the honest endpoint alone. -/
structure Request (B K R I : Type) [Field B] [Field K] [CommRing R] [LE R] where
  prior : Law R I
  m : Map B K
  sizes : FieldSizes B K
  distinct : sizes.extension.Nodup
  generator : K
  root : generator^4 = 7
  statement : I → FixedAirInputs.PublicData K
  observe : I → Raw → Answer K → R
  valid : ∀ i t a, 0 ≤ observe i t a ∧ observe i t a ≤ 1
  abort : I × Raw → Bool → R
  bounded : ∀ i b, 0 ≤ abort i b ∧ abort i b ≤ 1

variable (e : HybridExample.Embedding R) (p : Request B K R I)

abbrev Witness := ∀ i, FixedAirInputs.Witness p.m (p.statement i)

def source (w : Witness p) (i : I) : Raw → Observation K :=
  run p.generator (honest p.m p.sizes p.root (p.statement i) (w i))

def simulation (i : I) : Raw → Observation K :=
  run p.generator (simulator p.m (p.statement i))

/-- Normalized score equality after any independent history. The score may
include arbitrary additional randomness through its conditional mean. -/
theorem equal (w : Witness p) (score : I → Observation K → R) :
    (product p.prior (draws e)).avg (fun i => score i.1 (source p w i.1 i.2)) =
    (product p.prior (draws e)).avg (fun i => score i.1 (simulation p i.1 i.2)) := by
  rw [RawExperiment.average,RawExperiment.average]
  apply congrArg p.prior.avg
  funext i
  simp only [draws,Law.avg,RawExperiment.uniform,total_mul]
  rw [mapped _ (source p w i) (score i),mapped _ (simulation p i) (score i)]
  have eq := scores p.m p.sizes p.distinct p.root (p.statement i) (w i) (score i)
  exact congrArg (fun z => e.f (1/((SimulatorLaw.space RawExperiment.blocks).length:Rat)) * z) eq

def success (i : I) (out : Observation K) : R :=
  out.2.elim 0 (p.observe i out.1)

def rejection (sim : Bool) (i : I × Raw) : R :=
  if failed i then p.abort i sim else 0

/-- Score on an actual run, without conditioning or resampling on success. -/
def payoff (experiment : I → Raw → Observation K) (sim : Bool) (i : I × Raw) : R :=
  success p i.1 (experiment i.1 i.2) + rejection p sim i

def real (w : Witness p) : R :=
  (product p.prior (draws e)).avg (payoff p (source p w) false)

def simulated : R :=
  (product p.prior (draws e)).avg (payoff p (simulation p) true)

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem valid (w : Witness p) (sim : Bool) (i : I × Raw) :
    0 ≤ payoff p (source p w) sim i ∧ payoff p (source p w) sim i ≤ 1 := by
  have same : failed i = !(source p w i.1 i.2).2.isSome := by
    rw [source,run_success]
    rfl
  unfold payoff success rejection
  rw [same]
  cases (source p w i.1 i.2).2 with
  | none =>
    simp only [Option.elim_none,Option.isSome_none,Bool.not_false,if_true,AddCommMonoid.zero_add]
    exact p.bounded i sim
  | some a =>
    simp only [Option.elim_some,Option.isSome_some,Bool.not_true,Bool.false_eq_true,if_false,
      Semiring.add_zero]
    exact p.valid _ _ _

/-- Re-express only the simulator's successful score using the verified
raw law. This gives pointwise agreement on success in the coupling. -/
def couple (w : Witness p) :
    Abort R (real e p w) (simulated e p) (e.f HybridAbort.failure) where
  Coin := I × Raw
  d := product p.prior (draws e)
  fail := failed
  l := payoff p (source p w) false
  r := payoff p (source p w) true
  left := rfl
  right := by
    unfold simulated payoff
    rw [Law.add,Law.add,equal e p w (success p)]
  valid i := ⟨valid p w false i,valid p w true i⟩
  onSuccess i h := by simp only [payoff,rejection,h,Bool.false_eq_true,if_false]
  failure := le_of_eq (RawExperiment.failure e p.prior)

/-- Both endpoints are probabilities as a consequence of the observer's
pointwise range, even when the failure continuations differ. -/
theorem interval (w : Witness p) :
    (0 ≤ real e p w ∧ real e p w ≤ 1) ∧ (0 ≤ simulated e p ∧ simulated e p ≤ 1) := by
  let c := couple e p w
  have range (f : c.Coin → R) (ok : ∀ i, 0 ≤ f i ∧ f i ≤ 1) :
      0 ≤ c.d.avg f ∧ c.d.avg f ≤ 1 := by
    have lo := c.d.mono (f := fun _ => 0) (g := f) (fun i => (ok i).1)
    have hi := c.d.mono (f := f) (g := fun _ => 1) (fun i => (ok i).2)
    rw [Law.const] at lo hi
    exact ⟨lo,hi⟩
  constructor
  · rw [c.left]
    exact range c.l (fun i => (c.valid i).1)
  · rw [c.right]
    exact range c.r (fun i => (c.valid i).2)

theorem advantage (w : Witness p) :
    -e.f HybridAbort.failure ≤ real e p w - simulated e p ∧
      real e p w - simulated e p ≤ e.f HybridAbort.failure := (couple e p w).bound

/-- Identical abort behavior yields exact equality, without an abort loss. -/
theorem equal_of_common_abort (w : Witness p) (common : ∀ i, p.abort i false = p.abort i true) :
    real e p w = simulated e p := by
  have same : rejection p false = rejection p true := by
    funext i
    rw [rejection,rejection,common]
  unfold real simulated payoff
  rw [Law.add,Law.add,equal e p w (success p),same]

end
end Fastpq.Security.MaskLawEndpoint
