import Fastpq.Security.RawBatches
import Fastpq.Security.RawSwitch

/-! One ideal-oracle simulation with physical pre-disclosure swaps and
post-disclosure reads. Compute each intermediate probability directly
from its left execution. The only joins are equality of the right
execution with the next left execution, including the raw mask endpoint.
No bound on a transition or on its marked probability is an input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawSequence
open Std Lean.Grind Hybrid RawExperiment RawTargets MaskLawEndpoint
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R I B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K] {n t : Nat}

/-- The two measured probabilities of a comparison, with the branch
distribution retained. -/
def left (c : Comparison R) :=
  c.branches.avg (fun y => (c.edit y).d.avg fun i =>
    prob (c.edit y).ys (c.edit y).accept (((c.edit y).left i).run (c.edit y).x))

def right (c : Comparison R) :=
  c.branches.avg (fun y => (c.edit y).d.avg fun i =>
    prob (c.edit y).ys (c.edit y).accept (((c.edit y).right i).run (c.edit y).x))

def score (step : Fin n → Comparison R) (finish : R) (i : Nat) :=
  if h : i < n then left (step ⟨i,h⟩) else finish

def Joined (step : Fin n → Comparison R) (finish : R) :=
  ∀ i : Fin n, right (step i) = score step finish (i.val+1)

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem endpoint (step : Fin n → Comparison R) (finish : R) :
    score step finish n = finish := by simp [score]

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem adjacent {step : Fin n → Comparison R} {finish : R} (join : Joined step finish)
    (i : Nat) (lt : i < n) :
    (step ⟨i,lt⟩).connects (score step finish i) (score step finish (i+1)) :=
  ⟨by rw [score,dif_pos lt]; rfl,(join ⟨i,lt⟩).symm⟩

variable (e : HybridExample.Embedding R) (p : Request B K R I)
  (w : Witness p) (early : Fin batchCount → Batch R p.m t) (late : Fin t → ReadStep R B K)

def prior (i : Fin batchCount) := (early i).comparison e p.sizes p.distinct

def later (i : Fin t) := (late i).reads.comparison e p.sizes

def middle := score (later e p late) (real e p w) 0

def original := score (prior e p early) (middle e p w late) 0

/-- Adjacent pairs must represent the same computation at their shared
endpoint. The definitions include all 136 batches and allow zero later
reads. The last read joins to a single independently sampled raw block. -/
structure Consistent : Prop where
  swaps : Joined (prior e p early) (middle e p w late)
  reads : Joined (later e p late) (real e p w)

def switch (ok : Consistent e p w early late) :
    Switch e B K t (original e p w early late) (simulated e p) where
  History := I
  p := p
  w := w
  early := score (prior e p early) (middle e p w late)
  late := score (later e p late) (real e p w)
  starts := rfl
  middle := endpoint _ _
  batch i h := prior e p early ⟨i,h⟩
  read i h := late ⟨i,h⟩
  before := adjacent ok.swaps
  after := adjacent ok.reads
  reached i h := (early ⟨i,h⟩).prior_support e p.sizes p.distinct
  sources i h y a := ((early ⟨i,h⟩).branch y).source e p.sizes p.distinct a
  finish := endpoint _ _
  target := rfl

theorem one_request (early : Fin batchCount → Batch R p.m (2^40))
    (late : Fin (2^40) → ReadStep R B K) (ok : Consistent e p w early late) :
    -e.f (1/2^72) < original e p w early late - simulated e p ∧
      original e p w early late - simulated e p < e.f (1/2^72) :=
  RawExperiment.one_request (switch e p w early late ok)

private theorem interval (d : Law R I) (f : I → R) (bounds : ∀ i, 0 ≤ f i ∧ f i ≤ 1) :
    0 ≤ d.avg f ∧ d.avg f ≤ 1 := by
  have lo := d.mono (f := fun _ => 0) (g := f) (fun i => (bounds i).1)
  have hi := d.mono (f := f) (g := fun _ => 1) (fun i => (bounds i).2)
  rw [Law.const] at lo hi
  exact ⟨lo,hi⟩

theorem left_interval (c : Comparison R) : 0 ≤ left c ∧ left c ≤ 1 := by
  apply interval
  intro i
  apply interval
  intro j
  let x := c.edit i
  let v := (x.left j).run x.x
  have unit : mass x.ys v = 1 := ((x.left j).norm x.x).trans x.unit
  change 0 ≤ prob x.ys x.accept v ∧ prob x.ys x.accept v ≤ 1
  constructor
  · apply total_nonneg
    intro y
    split
    · exact OrderedRing.sq_nonneg
    · exact le_refl _
  · rw [← unit]
    apply total_mono
    intro y
    split
    · exact le_refl _
    · exact OrderedRing.sq_nonneg

theorem original_interval :
    0 ≤ original e p w early late ∧ original e p w early late ≤ 1 := by
  have existsBatch : 0 < batchCount := by decide
  unfold original
  rw [score,dif_pos existsBatch]
  exact left_interval _

/-- Data for a single switch. A later request can use a different
history space, witness, public input and observer. -/
structure RequestStep (e : HybridExample.Embedding R) (B K : Type)
    [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (t : Nat) where
  Index : Type
  request : Request B K R Index
  witness : Witness request
  batch : Fin batchCount → Batch R request.m t
  read : Fin t → ReadStep R B K
  joined : Consistent e request witness batch read

/-- The game values are identified with measured endpoints. Lean derives
the unit interval as well as the accumulated bound for any positive
number of requests. -/
theorem sequential {m : Nat} (count : 0 < m) (game : Nat → R)
    (step : Fin m → RequestStep e B K t)
    (before : ∀ i : Fin m, game i.val = original e (step i).request (step i).witness
      (step i).batch (step i).read)
    (after : ∀ i : Fin m, game (i.val+1) = simulated e (step i).request)
    {u v : R} (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let budget := (m:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ game 0 - game m ∧ game 0 - game m ≤ 1) ∧
    (-budget ≤ game 0 - game m ∧ game 0 - game m ≤ budget) := by
  refine RawExperiment.sequential (B := B) (K := K) game ?_ ?_ hu hu' hv hv'
  · intro i hi
    cases i with
    | zero =>
      rw [before ⟨0,count⟩]
      exact original_interval _ _ _ _ _
    | succ i =>
      rw [after ⟨i,hi⟩]
      exact (MaskLawEndpoint.interval e _ (step ⟨i,hi⟩).witness).2
  · intro i hi
    rw [before ⟨i,hi⟩,after ⟨i,hi⟩]
    exact switch _ _ _ _ _ (step ⟨i,hi⟩).joined

end
end Fastpq.Security.RawSequence
