import Fastpq.Security.RawOperations
import Fastpq.Security.RawReadPartition

/-! Appendix C.5. Factor the sample tape into a branch, an operand and
residual noise. Perform all local checks directly on the packed samples.
The finite partitions and the two complete runs at every cut are derived. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawOperations
open Std Lean.Grind Hybrid RawExperiment RawExecution RawTargets
open MaskLawEndpoint QuerySampler OpeningView
attribute [local instance] Semiring.natCast
noncomputable section

variable {R I J S B K Ω : Type} [CommRing R] [LE R]
  {d : Law R Ω} {c : Comparison R} {p : Stream Ω S} {out : Ω → S → R}
  {head n tail : Nat} {i : Fin n} {frames : ∀ y, Frame R (c.edit y).Coin (c.edit y).ys}

/-- The residual law can depend on the branch and on the operand.
The mass equality is on a single entry, before summing over the noise. -/
structure Layout (d : Law R Ω) (c : Comparison R) where
  Noise : ∀ y, (c.edit y).Coin → Type
  rest : ∀ y j, Law R (Noise y j)
  pack : ∀ y j, Noise y j → Ω
  decode : ∀ y, Ω → (c.edit y).Coin
  inverse : ∀ y j, ∀ k ∈ (rest y j).atoms, decode y (pack y j k) = j
  cover : (c.branches.atoms.flatMap fun y =>
    (c.edit y).d.atoms.flatMap fun j =>
      (rest y j).atoms.map (pack y j)).Perm d.atoms
  point : ∀ y j, ∀ k ∈ (rest y j).atoms,
    d.w (pack y j k) = c.branches.w y * (c.edit y).d.w j * (rest y j).w k

def Layout.partition (l : Layout d c) : Partition d c :=
  Partition.ofPermutation l.Noise l.rest l.pack l.cover l.point

structure Packed (d : Law R Ω) (p : Stream Ω S) (out : Ω → S → R)
    (head : Nat) (i : Fin n) (tail : Nat) (c : Comparison R)
    (frames : ∀ y, Frame R (c.edit y).Coin (c.edit y).ys) where
  layout : Layout d c
  basis : ∀ y, Ω → Basis S (frames y)
  steps : ∀ y j, ∀ k ∈ (layout.rest y j).atoms,
    let u := layout.pack y j k
    Steps (basis y u) p out (c.edit y).accept head i tail u j

def Packed.model (a : Packed d p out head i tail c frames) :
    Model d p out head i tail c frames where
  partition := a.layout.partition
  operand := a.layout.decode
  unpack y j u hu := by
    obtain ⟨k,hk,rfl⟩ := List.mem_map.mp hu
    exact a.layout.inverse y j k hk
  basis := a.basis
  steps y j u hu := by
    obtain ⟨k,hk,rfl⟩ := List.mem_map.mp hu
    exact a.steps y j k hk

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  (e : HybridExample.Embedding R)

/-- Equal-length uniform residual blocks. Once the packed rows are known
the point masses follow from counting their entries. -/
private def rectangle (part : Partition d c) (width : c.Branch → Nat)
    (pos : ∀ y, 0 < width y)
    (pack : ∀ y, (c.edit y).Coin → Fin (width y) → Ω)
    (decode : ∀ y, Ω → (c.edit y).Coin)
    (inverse : ∀ y j k, decode y (pack y j k) = j)
    (shape : ∀ y j, part.fiber y j = (List.finRange (width y)).map (pack y j))
    (same : ∀ y j k l, d.w (pack y j k) = d.w (pack y j l)) : Layout d c where
  Noise y _ := Fin (width y)
  rest y _ := uniform e (List.finRange (width y)) (by rw [List.length_finRange]; exact pos y)
  pack := pack
  decode := decode
  inverse y j k _ := inverse y j k
  cover := by
    have perm := part.full
    rw [show part.fiber = fun y j => (List.finRange (width y)).map (pack y j) from
      funext fun y => funext (shape y)] at perm
    exact perm
  point y j k _ := by
    have mass := part.weight y j
    rw [shape] at mass
    have flat (ks : List (Fin (width y))) :
        total (ks.map (pack y j)) d.w = (ks.length:R) * d.w (pack y j k) := by
      induction ks with
      | nil => rw [List.map_nil,total,List.length_nil,Semiring.natCast_zero,Semiring.zero_mul]
      | cons i ks ih =>
        rw [List.map_cons,total,ih,same y j i k,List.length_cons,Semiring.natCast_succ]
        grind only
    rw [flat,List.length_finRange] at mass
    change _ = _ * e.f (1/((List.finRange (width y)).length:Rat))
    have one := e.natural 1
    simp only [Semiring.natCast_one] at one
    have scale : (width y:R) * e.f (1/(width y:Rat)) = 1 := by
      rw [← e.natural,← e.mul,Rat.mul_comm,
        Rat.div_mul_cancel (Rat.ne_of_gt (Rat.natCast_pos.mpr (pos y))),one]
    rw [List.length_finRange,← mass]
    grind only

/-- A uniform auxiliary tape grouped by the operand of an early batch.
Only a permutation and a decoding rule are needed, even with a
nonuniform history. -/
def Layout.uniform (c : Comparison R) (xs : List J) (pos : 0 < xs.length)
    (width : c.Branch → Nat) (positive : ∀ y, 0 < width y)
    (pack : ∀ y, (c.edit y).Coin → Fin (width y) → J)
    (decode : ∀ y, J → (c.edit y).Coin)
    (inverse : ∀ y j k, decode y (pack y j k) = j)
    (cover : ∀ y, ((c.edit y).d.atoms.flatMap fun j => List.ofFn (pack y j)).Perm xs)
    (flat : ∀ y i j, (c.edit y).d.w i = (c.edit y).d.w j) :
    Layout (product c.branches (RawExperiment.uniform e xs pos)) c :=
  rectangle e (Partition.uniformRows e c xs pos (fun y j => List.ofFn (pack y j)) cover
    (fun _ _ _ => List.length_ofFn.trans List.length_ofFn.symm) flat)
    width positive (fun y j k => (y,pack y j k)) (fun y u => decode y u.2)
    inverse (by
      intro y j
      change (List.ofFn (pack y j)).map (y,·) = _
      simp only [List.map_ofFn,List.finRange,Function.comp_def]) (fun _ _ _ _ => rfl)

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K] {q : Nat}

/-- After disclosure the zero-scalar pad layout suffices for every
scalar. All four sampling factors are accounted for by the product. -/
def Layout.read (s : FieldSizes B K) (r : Reads R I B K)
    (xs : List J) (pos : 0 < xs.length) (width : I → Nat)
    (positive : ∀ i, 0 < width i)
    (pack : ∀ i, K → Nat × Pads B → Fin (width i) → J)
    (decode : I → K → J → Nat × Pads B)
    (inverse : ∀ i t j k, decode i t (pack i t j k) = j)
    (cover : ∀ i, (Partition.readLayout s (r.hidden i) (pack i)).Perm xs) :
    Layout (product r.prior (RawExperiment.uniform e xs pos)) (r.comparison e s) :=
  rectangle e (Partition.readRows e s r xs pos width pack cover)
    (fun y => width y.1) (fun y => positive y.1) (fun y j k => (y.1,pack y.1 y.2 j k))
    (fun y u => decode y.1 y.2 u.2) (fun y => inverse y.1 y.2)
    (by
      intro y j
      change (List.ofFn (pack y.1 y.2 j)).map (y.1,·) = _
      simp only [List.map_ofFn,List.finRange,Function.comp_def]) (fun _ _ _ _ => rfl)

variable (a : Request B K R I) (w : Witness a) (extra : Law R J) (z : Run I J S K)

structure LayoutCircuit (q : Nat) where
  batches : Fin batchCount → BatchPlan R a.m q
  reads : Fin q → ReadPlan R B K
  swaps : ∀ i, Packed (population e a extra) (first z) (observe a z) 0 i q
    (((batches i).batch i).comparison e a.sizes a.distinct)
    (fun y => ((batches i).operation y).frame)
  queries : ∀ i, Packed (population e a extra) (last z) (observe a z) batchCount i 0
    (((reads i).read i).reads.comparison e a.sizes)
    (fun y => ((reads i).operation y.1 y.2).frame y.2)
  storage : Storage a w z q

variable {e a w extra z}

def LayoutCircuit.circuit (ok : LayoutCircuit e a w extra z q) : Circuit e a w extra z q :=
  ⟨ok.batches,ok.reads,fun i => (ok.swaps i).model,fun i => (ok.queries i).model,ok.storage⟩

def LayoutCircuit.realizes (ok : LayoutCircuit e a w extra z q) :=
  ok.circuit.realizes

theorem layout_request (ok : LayoutCircuit e a w extra z (2^40)) :
    -e.f (1/2^72) < actual e a extra z (2^40) - simulated e a ∧
    actual e a extra z (2^40) - simulated e a < e.f (1/2^72) :=
  one_request ok.circuit

open AdaptiveReplies RequestIteration
variable {H : Type} (e : HybridExample.Embedding R)

def LayoutTests (p : H → Public B K R H) (runs : ∀ h, Producer (p h) q) : Prop :=
  ∀ h, ∃ w : ∀ i, FixedAirInputs.Witness (p h).m ((p h).statement i),
    ∀ test : H → Bool, Nonempty
      (LayoutCircuit e (successEvent (p h) test) w (runs h).extra (runs h).run q)

theorem LayoutTests.tests {p : H → Public B K R H} {runs : ∀ h, Producer (p h) q}
    (ok : LayoutTests e p runs) : Tests e p runs := by
  intro h
  obtain ⟨w,hw⟩ := ok h
  refine ⟨w,?_⟩
  intro test
  obtain ⟨circuit⟩ := hw test
  exact ⟨circuit.circuit⟩

theorem layout_sequential (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) (2^40))
    (ok : ∀ i ∈ schedule, LayoutTests e (plans i) (runs i))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => AdaptiveReplies.actual e (plans i) (runs i)))
      score).f h - (iterate (schedule.map (fun i => AdaptiveReplies.simulated e (plans i)))
      score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  RawOperations.sequential e schedule plans runs (fun i hi => LayoutTests.tests e (ok i hi)) score h

end
end Fastpq.Security.RawOperations
