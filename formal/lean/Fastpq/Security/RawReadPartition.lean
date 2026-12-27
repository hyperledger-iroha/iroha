import Fastpq.Security.RawPartition

/-! Post-disclosure partitions of the finite experiment in Appendix C.5.
One auxiliary sample encodes a scalar, a parent label, a retained trace pad
and a remainder. A layout using only the zero-scalar fiber suffices. The
actual scalar is allowed to control the query and its entire continuation. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawExecution.Partition
open Std Lean.Grind Hybrid RawExperiment QuerySampler OpeningView
attribute [local instance] Semiring.natCast
noncomputable section
variable {R I J X Y B K : Type}

private theorem blocks_perm (xs : List X) {f g : X → List Y} (p : ∀ x, (f x).Perm (g x)) :
    (xs.flatMap f).Perm (xs.flatMap g) := by
  induction xs with
  | nil => exact .refl _
  | cons x xs ih =>
    rw [List.flatMap_cons,List.flatMap_cons]
    exact (p x).append ih

private theorem block_length (xs : List X) (f : X → List Y) (n : Nat)
    (len : ∀ x, (f x).length = n) : (xs.flatMap f).length = xs.length * n := by
  rw [List.length_flatMap,show (fun x => (f x).length) = fun _ => n from funext len]
  exact tally_const _ _

private theorem split_mass (n k l m w : Nat)
    (len : n = k * (l * (m * w))) (ok : 0 < n) :
    (w:Rat) * (1/(n:Rat)) = (1/(k:Rat)) * ((1/(l:Rat)) * (1/(m:Rat))) := by
  have hw : 0 < w := Nat.pos_of_ne_zero (by
    intro eq
    rw [eq,Nat.mul_zero,Nat.mul_zero,Nat.mul_zero] at len
    omega)
  have cancel := Rat.mul_inv_cancel _ (Rat.ne_of_gt (Rat.natCast_pos.mpr hw))
  simp only [len,Rat.natCast_mul,Rat.div_def,Rat.inv_mul_rev,Rat.one_mul]
  grind only

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]

/-- Explicit sample order at a fixed history. The pad list used here is
independent of the scalar. `readRows` justifies this choice. -/
def readLayout (s : FieldSizes B K) (h : Hidden B K) {n : Nat}
    (pack : K → Nat × Pads B → Fin n → J) : List J :=
  s.extension.flatMap fun t => labels.flatMap fun l =>
    (h.a.fiber 0).flatMap fun p => List.ofFn (pack t (l,p))

theorem readLayout_length (s : FieldSizes B K) (h : Hidden B K) {n : Nat}
    (pack : K → Nat × Pads B → Fin n → J) :
    (readLayout s h pack).length =
      s.extension.length * (labels.length * ((h.a.fiber 0).length * n)) := by
  apply block_length
  intro t
  apply block_length
  intro l
  apply block_length
  exact fun _ => List.length_ofFn

variable [CommRing R] [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  (e : HybridExample.Embedding R) (s : FieldSizes B K) (r : Reads R I B K)
  (xs : List J) (pos : 0 < xs.length)
  (width : I → Nat)
  (pack : ∀ i, K → Nat × Pads B → Fin (width i) → J)
  (cover : ∀ i, (readLayout s (r.hidden i) (pack i)).Perm xs)

private theorem reorder (h : Hidden B K) {n : Nat}
    (f : K → Nat × Pads B → Fin n → J) :
    (s.extension.flatMap fun t =>
      (law e s h t).atoms.flatMap fun c => List.ofFn (f t c)).Perm (readLayout s h f) := by
  apply blocks_perm
  intro t
  simp only [law,product,pads,uniform,List.flatMap_assoc,List.flatMap_map]
  apply blocks_perm
  intro l
  exact (h.a.independent s t 0).flatMap_right (fun p => List.ofFn (f t (l,p)))

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem repeated (ys : List X) (a : R) :
    total ys (fun _ => a) = (ys.length:R) * a := by
  induction ys with
  | nil => rw [total,List.length_nil,Semiring.natCast_zero,Semiring.zero_mul]
  | cons y ys ih =>
    rw [total,ih,List.length_cons,Semiring.natCast_succ,Semiring.right_distrib,
      Semiring.one_mul,AddCommMonoid.add_comm]

include cover pos in
private theorem read_mass (i : I) (t : K) (c : Nat × Pads B) :
    (width i:R) * e.f (1/(xs.length:Rat)) =
      (HybridEnvelope.scalars e s).w t * (law e s (r.hidden i) t).w c := by
  have len := (cover i).length_eq.symm.trans (readLayout_length s (r.hidden i) (pack i))
  have scalar : HybridExample.rho = 1/(s.extension.length:Rat) := by
    rw [s.quartic,s.baseCount]
    rfl
  change _ = e.f HybridExample.rho *
    (e.f (1/(labels.length:Rat)) * e.f (1/(((r.hidden i).a.fiber t).length:Rat)))
  rw [scalar,((r.hidden i).a.independent s t 0).length_eq,← e.natural,← e.mul,
    ← e.mul,← e.mul,split_mass _ _ _ _ _ len pos]

/-- A conditional scalar, label and pad for each history, using one
independent uniform list of auxiliary samples. A permutation is required
only for the layout at zero. Neither masses nor averages are premises. -/
def readRows :
    Partition (product r.prior (uniform e xs pos)) (r.comparison e s) where
  fiber y c := (List.ofFn (pack y.1 y.2 c)).map (y.1,·)
  full := by
    simp only [Reads.comparison,Patch.edit,product,uniform,HybridEnvelope.scalars,
      List.flatMap_assoc,List.flatMap_map]
    apply blocks_perm
    intro i
    have p := ((reorder e s (r.hidden i) (pack i)).trans (cover i)).map (i,·)
    simp only [List.map_flatMap] at p
    exact p
  weight y c := by
    change total ((List.ofFn (pack y.1 y.2 c)).map (y.1,·))
      (fun z => r.prior.w z.1 * e.f (1/(xs.length:Rat))) =
        r.prior.w y.1 * (HybridEnvelope.scalars e s).w y.2 * (law e s (r.hidden y.1) y.2).w c
    let k := e.f (1/(xs.length:Rat))
    have const (js : List J) : total (js.map (y.1,·))
        (fun z => r.prior.w z.1 * k) = total js (fun _ => r.prior.w y.1 * k) := by
      induction js <;> simp only [List.map_nil,List.map_cons,total, *]
    rw [const,repeated,List.length_ofFn,Semiring.mul_assoc (r.prior.w y.1),
      ← read_mass e s r xs pos width pack cover y.1 y.2 c]
    unfold k
    grind only

include cover in
/-- Relate the global score directly to the post-disclosure read.
Only the output of the computation on an individual packed sample has
to agree. The expectation over each of the four sampling stages follows. -/
theorem read_average (localScore : I → K → Nat × Pads B → R) (f : I × J → R)
    (same : ∀ i t c j, f (i,pack i t c j) = localScore i t c) :
    (product r.prior (uniform e xs pos)).avg f =
      r.prior.avg (fun i => (HybridEnvelope.scalars e s).avg fun t =>
        (law e s (r.hidden i) t).avg (localScore i t)) := by
  have result := RawExecution.average (readRows e s r xs pos width pack cover)
    (fun y => localScore y.1 y.2) f (by
      intro y c w hw
      change w ∈ (List.ofFn (pack y.1 y.2 c)).map (y.1,·) at hw
      obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hw
      obtain ⟨k,rfl⟩ := List.mem_ofFn.mp hj
      exact same y.1 y.2 c k)
  exact result.trans (RawExperiment.average r.prior (HybridEnvelope.scalars e s)
    (fun y => (law e s (r.hidden y.1) y.2).avg (localScore y.1 y.2)))

variable (a : MaskLawEndpoint.Request B K R I)
  (hidden : I × Raw → Hidden B K)
  (query : ∀ i t, Patch R (hidden i) t)

/-- A read retaining the original history and independent scheduled tapes.
The additional sample supplies the conditional scalar, label and pad. -/
def rawRead : ReadStep R B K :=
  ⟨I × Raw, ⟨product a.prior (draws e),hidden,query⟩⟩

/-- Direct instance for the population used by `RawExecution.Realizes.late`.
The finite layout can depend on the earlier history and raw schedule. -/
def rawReadRows (width : I × Raw → Nat)
    (pack : ∀ i, K → Nat × Pads B → Fin (width i) → J)
    (cover : ∀ i, (readLayout a.sizes (hidden i) (pack i)).Perm xs) :
    Partition (population e a (uniform e xs pos))
      ((rawRead e a hidden query).reads.comparison e a.sizes) :=
  readRows e a.sizes (rawRead e a hidden query).reads xs pos width pack cover

end
end Fastpq.Security.RawExecution.Partition
