import Fastpq.Security.RawExecution

/-! Construct the finite partitions of Appendix C.5 from sample layouts.
The first construction permits arbitrary conditional residual randomness.
The uniform construction uses just a permutation and equal block lengths.
Both count repeated occurrences separately. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawExecution.Partition
open Std Lean.Grind Hybrid RawExperiment RawTargets
attribute [local instance] Semiring.natCast
noncomputable section
variable {R I J Ω X : Type} [CommRing R]

private theorem mapped (xs : List I) (f : I → J) (w : J → R) :
    total (xs.map f) w = total xs (fun i => w (f i)) := by
  induction xs <;> simp only [List.map_nil,List.map_cons,total, *]

private theorem consecutive (xs : List I) (f g : I → List J)
    (p : ∀ i, (f i).Perm (g i)) : (xs.flatMap f).Perm (xs.flatMap g) := by
  induction xs with
  | nil => exact .refl _
  | cons i xs ih => rw [List.flatMap_cons,List.flatMap_cons]; exact (p i).append ih

variable [LE R] {c : Comparison R} {d : Law R Ω}

/-- Pack a local branch, coin and residual random variable into a sample.
Only the probabilities of individual outcomes are compared. The residual
law may depend on both the branch and the particular local coin. -/
def ofPermutation (noise : ∀ y, (c.edit y).Coin → Type)
    (rest : ∀ y i, Law R (noise y i)) (pack : ∀ y i, noise y i → Ω)
    (cover : (c.branches.atoms.flatMap fun y =>
      (c.edit y).d.atoms.flatMap fun i =>
        (rest y i).atoms.map (pack y i)).Perm d.atoms)
    (mass : ∀ y i, ∀ j ∈ (rest y i).atoms,
      d.w (pack y i j) = c.branches.w y * (c.edit y).d.w i * (rest y i).w j) :
    Partition d c where
  fiber y i := (rest y i).atoms.map (pack y i)
  full := cover
  weight y i := by
    rw [mapped]
    have scale (xs : List (noise y i)) (sub : xs ⊆ (rest y i).atoms) :
        total xs (fun j => d.w (pack y i j)) =
          c.branches.w y * (c.edit y).d.w i * total xs (rest y i).w := by
      induction xs with
      | nil => rw [total,total,Semiring.mul_zero]
      | cons j xs ih =>
        rw [total,total,mass y i j (sub (.head _)),ih (fun _ h => sub (.tail _ h)),
          Semiring.left_distrib]
    rw [scale _ (fun _ h => h),(rest y i).normalized,Semiring.mul_one]

/-- A new representation of the same global samples, preserving repetitions
and point masses. The local comparison need not be changed. -/
def reindex (p : Partition d c) {other : Law R X} (f : Ω → X)
    (cover : (d.atoms.map f).Perm other.atoms) (mass : ∀ w, other.w (f w) = d.w w) :
    Partition other c where
  fiber y i := (p.fiber y i).map f
  full := by
    have h := (p.full.map f).trans cover
    simp only [List.map_flatMap] at h
    exact h
  weight y i := by rw [mapped]; simp only [mass]; exact p.weight y i

omit [LE R] in
private theorem constant (xs : List I) (a : R) :
    total xs (fun _ => a) = (xs.length:R) * a := by
  induction xs with
  | nil => rw [total,List.length_nil,Semiring.natCast_zero,Semiring.zero_mul]
  | cons i xs ih =>
    rw [total,ih,List.length_cons,Semiring.natCast_succ,Semiring.right_distrib,
      Semiring.one_mul,AddCommMonoid.add_comm]

private theorem normalized (l : Law R I) (a : R) (flat : ∀ i, l.w i = a) :
    (l.atoms.length:R) * a = 1 := by
  rw [← constant,← show l.w = (fun _ => a) from funext flat]
  exact l.normalized

/-- A local outcome receives exactly its probability from all occurrences
of its block. Normalization of both laws determines the common mass.
No division in the observer's scalar ring is required. -/
private theorem balance (l : Law R I) (w : R) (xs : List J)
    (unit : (xs.length:R) * w = 1) (flat : ∀ i j, l.w i = l.w j)
    (row : I → List J) (same : ∀ i j, (row i).length = (row j).length)
    (cover : (l.atoms.flatMap row).Perm xs) (i : I) :
    ((row i).length:R) * w = l.w i := by
  have len : xs.length = l.atoms.length * (row i).length := by
    rw [← cover.length_eq,List.length_flatMap]
    have sizes : (fun j => (row j).length) = (fun _ => (row i).length) :=
      funext (fun j => same j i)
    rw [sizes]
    exact tally_const _ _
  rw [len,Semiring.natCast_mul,Semiring.mul_assoc] at unit
  have h := normalized l (l.w i) (fun j => flat j i)
  calc
    _ = ((row i).length:R) * w * ((l.atoms.length:R) * l.w i) :=
      by rw [h,Semiring.mul_one]
    _ = ((l.atoms.length:R) * ((row i).length:R) * w) * l.w i := by grind only
    _ = _ := by rw [Semiring.mul_assoc (l.atoms.length:R),unit,Semiring.one_mul]

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- Draw a branch from its original law and an independent auxiliary
sample uniformly from `xs`. For every branch, listing the samples grouped
by their local operand is a permutation of `xs`. Equal group sizes then
suffice for a uniform local coin, even for branch-dependent alphabets. -/
def uniformRows (e : HybridExample.Embedding R) (c : Comparison R)
    (xs : List J) (pos : 0 < xs.length)
    (row : ∀ y, (c.edit y).Coin → List J)
    (cover : ∀ y, ((c.edit y).d.atoms.flatMap (row y)).Perm xs)
    (same : ∀ y i j, (row y i).length = (row y j).length)
    (flat : ∀ y i j, (c.edit y).d.w i = (c.edit y).d.w j) :
    Partition (product c.branches (uniform e xs pos)) c where
  fiber y i := (row y i).map (y,·)
  full := by
    apply consecutive
    intro y
    have p := (cover y).map (y,·)
    rw [List.map_flatMap] at p
    exact p
  weight y i := by
    let w := e.f (1/(xs.length:Rat))
    have unit : (xs.length:R) * w = 1 :=
      normalized (uniform e xs pos) w (fun _ => rfl)
    rw [mapped]
    change total (row y i) (fun _ => c.branches.w y * w) = _
    rw [constant,← balance _ w xs unit (flat y) _ (same y) (cover y) i]
    grind only


variable {B K : Type} [Field B] [Field K] {t : Nat}
  (e : HybridExample.Embedding R) (a : MaskLawEndpoint.Request B K R I)

/-- Use the actual population of histories, raw draws and auxiliary coins.
The fresh operand comes from the auxiliary coordinate. Its alphabet and
the number of remaining choices may depend on all earlier draws. -/
def batch (branch : I × Raw → Branch R a.m t) : Batch R a.m t :=
  ⟨I × Raw,product a.prior (draws e),branch⟩

variable (branch : I × Raw → Branch R a.m t) (xs : List J) (pos : 0 < xs.length)
  (width : I × Raw → Nat)
  (pack : ∀ y, (branch y).Coin → Fin (width y) → J)
  (cover : ∀ y, ((branch y).xs.flatMap fun i => List.ofFn (pack y i)).Perm xs)

/-- A permutation of the auxiliary tape for each history supplies all
partition obligations, including branch and local masses. No restriction
is placed on the distribution of histories. -/
def batchRows :
    Partition (population e a (uniform e xs pos))
      ((batch e a branch).comparison e a.sizes a.distinct) :=
  uniformRows e ((batch e a branch).comparison e a.sizes a.distinct) xs pos
    (fun y i => List.ofFn (pack y i)) cover
    (fun _ _ _ => List.length_ofFn.trans List.length_ofFn.symm) (fun _ _ _ => rfl)

include cover in
/-- A pointwise simulation on packed outcomes is enough to compute the
global expectation. The common repetition count cancels by normalization. -/
theorem batch_average (localScore : ∀ y, (branch y).Coin → R)
    (f : Sample I J → R) (same : ∀ y i j, f (y,pack y i j) = localScore y i) :
    (population e a (uniform e xs pos)).avg f =
      (product a.prior (draws e)).avg (fun y =>
        (uniform e (branch y).xs (branch y).pos).avg (localScore y)) := by
  apply RawExecution.average (batchRows e a branch xs pos width pack cover) localScore
  intro y i w hw
  change w ∈ (List.ofFn (pack y i)).map (y,·) at hw
  obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hw
  obtain ⟨k,rfl⟩ := List.mem_ofFn.mp hj
  exact same y i k

end
end Fastpq.Security.RawExecution.Partition
