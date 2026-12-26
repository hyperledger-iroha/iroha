import Std

/-!
Finite counting model. A draw selects one list index with equal probability.
Theorems compare the complete output lists up to permutation, or count the
indices producing each value. No oracle, transcript or computational assumption.
-/

namespace UniformMask
open Lean.Grind

/-- A permutation between possibly different types, given with its inverse. -/
structure Bijection (A : Type u) (B : Type v) where
  forward : A → B
  backward : B → A
  left : ∀ x, backward (forward x) = x
  right : ∀ y, forward (backward y) = y

/-- A full finite sample space with one entry per possible draw. -/
structure Enumeration (A : Type u) where
  values : List A
  once : values.Nodup
  all : ∀ x, x ∈ values

variable {A : Type u} {B : Type v}

theorem Bijection.inj (p : Bijection A B) : Function.Injective p.forward := by
  intro x y xy
  exact (p.left x).symm.trans ((congrArg p.backward xy).trans (p.left y))

def Enumeration.transport (s : Enumeration A) (p : Bijection A B) : Enumeration B where
  values := s.values.map p.forward
  once := List.pairwise_map.mpr (s.once.imp (fun h eq => h (p.inj eq)))
  all := fun y => List.mem_map.mpr ⟨p.backward y, s.all _, p.right y⟩

theorem Enumeration.perm (s t : Enumeration A) : s.values.Perm t.values := by
  classical
  apply List.perm_iff_count.mpr
  intro x
  simp only [s.once.count, t.once.count, s.all, t.all, if_true]

/-- Ordered Cartesian product, giving independent uniform draws. -/
def Enumeration.product (s : Enumeration A) (t : Enumeration B) : Enumeration (A × B) where
  values := s.values.flatMap fun x => t.values.map fun y => (x, y)
  once := by
    apply List.pairwise_flatMap.mpr
    constructor
    · intro x _
      apply List.pairwise_map.mpr
      exact t.once.imp (fun h eq => h (congrArg Prod.snd eq))
    · apply s.once.imp
      intro x y xy a ha b hb eq
      obtain ⟨j, _, rfl⟩ := List.mem_map.mp ha
      obtain ⟨k, _, rfl⟩ := List.mem_map.mp hb
      exact xy (congrArg Prod.fst eq)
  all := fun xy => List.mem_flatMap.mpr
    ⟨xy.1, s.all _, List.mem_map.mpr ⟨xy.2, t.all _, rfl⟩⟩

/-- Normalization without division. An equal-count list is a permutation of
complete copies of any enumeration of the output space. -/
theorem copies [DecidableEq A] (out : Enumeration A) (xs : List A)
    (balanced : ∀ x y, xs.count x = xs.count y) (x : A) :
    xs.Perm (List.replicate (xs.count x) out.values).flatten ∧
    xs.length = xs.count x * out.values.length := by
  have count (n : Nat) (y : A) :
      (List.replicate n out.values).flatten.count y = n := by
    induction n with
    | zero => rfl
    | succ n ih =>
      rw [List.replicate_succ, List.flatten_cons, List.count_append, ih,
        out.once.count, if_pos (out.all y), Nat.add_comm]
  have len (n : Nat) :
      (List.replicate n out.values).flatten.length = n * out.values.length := by
    induction n with
    | zero => simp
    | succ n ih =>
      rw [List.replicate_succ, List.flatten_cons, List.length_append, ih,
        Nat.succ_mul, Nat.add_comm]
  have perm : xs.Perm (List.replicate (xs.count x) out.values).flatten := by
    apply List.perm_iff_count.mpr
    intro y
    rw [count, balanced y x]
  exact ⟨perm, perm.length_eq.trans (len _)⟩

section Additive

open AddCommMonoid AddCommGroup

variable {M : Type u} {O : Type v} {E : Type w} [AddCommGroup M] [AddCommGroup O]

/-- The map is onto the *joint* observation space. -/
structure Projection (M : Type u) (O : Type v) [AddCommGroup M] [AddCommGroup O] where
  L : M → O
  add : ∀ x y, L (x + y) = L x + L y
  onto : Function.Surjective L

def translate (t : M) : Bijection M M where
  forward m := m + t
  backward m := m - t
  left _ := add_sub_cancel
  right _ := sub_add_cancel

variable (p : Projection M O)

def Projection.observe (a : O) (m : M) := p.L m + a

def Projection.Fiber (a x : O) := { m : M // p.observe a m = x }

private theorem hit (x a z : O) : x + a = z ↔ x = z - a := by
  rw [eq_comm, ← sub_eq_iff, eq_comm]

theorem Projection.attained (a x : O) : Nonempty (p.Fiber a x) := by
  obtain ⟨m, hm⟩ := p.onto (x - a)
  exact ⟨⟨m, (hit _ _ _).mpr hm⟩⟩

/-- Any mask mapping to this difference implements the required translation. -/
theorem Projection.translation (a b x y : O) (t : M)
    (ht : p.L t = (y - b) - (x - a)) (m : M) :
    p.observe a m = x ↔ p.observe b (m + t) = y := by
  unfold observe
  rw [hit, hit, p.add, ht]
  rw [← add_left_inj (a := p.L m) (b := x - a) ((y - b) - (x - a))]
  rw [add_comm (x - a), sub_add_cancel]

/-- Explicit maps on the two subtype fibers. -/
def Projection.fiberMap (a b x y : O) (t : M)
    (ht : p.L t = (y - b) - (x - a)) : Bijection (p.Fiber a x) (p.Fiber b y) where
  forward m := ⟨m.val + t, (p.translation a b x y t ht _).mp m.property⟩
  backward n := ⟨n.val - t, (p.translation a b x y t ht _).mpr
    (by rw [sub_add_cancel]; exact n.property)⟩
  left _ := Subtype.ext add_sub_cancel
  right _ := Subtype.ext sub_add_cancel

theorem Projection.fiber_bijection (a b x y : O) :
    Nonempty (Bijection (p.Fiber a x) (p.Fiber b y)) := by
  obtain ⟨t, ht⟩ := p.onto ((y - b) - (x - a))
  exact ⟨p.fiberMap a b x y t ht⟩

/-- Every output has the same multiplicity for arbitrary fixed offsets. -/
theorem Projection.equal_count [DecidableEq O] (s : Enumeration M) (a b x y : O) :
    (s.values.map (p.observe a)).count x = (s.values.map (p.observe b)).count y := by
  obtain ⟨t, ht⟩ := p.onto ((y - b) - (x - a))
  have h : (s.values.map (· + t)).Perm s.values := (s.transport (translate t)).perm s
  rw [← (h.map (p.observe b)).count_eq y]
  simp only [List.count_eq_countP, List.countP_map]
  apply List.countP_congr
  intro m _
  simpa only [Function.comp_apply, beq_iff_eq] using p.translation a b x y t ht m

/-- Exact equality of the distributions, represented as a permutation. -/
theorem Projection.same_law (s : Enumeration M) (a b : O) :
    (s.values.map (p.observe a)).Perm (s.values.map (p.observe b)) := by
  classical
  exact List.perm_iff_count.mpr (fun x => p.equal_count s a b x x)

/-- Each output occurs in exactly the same fraction of uniform mask draws.
The multiplication form avoids division and rounding. -/
theorem Projection.normalization [DecidableEq O] (s : Enumeration M)
    (out : Enumeration O) (a x : O) :
    s.values.length = (s.values.map (p.observe a)).count x * out.values.length := by
  simpa only [List.length_map] using
    (copies out (s.values.map (p.observe a)) (p.equal_count s a a) x).2

/-- The offset may depend on an independent extra draw. The extra draw is
retained in the joint distribution, and repeated extra values are permitted. -/
theorem Projection.independent (s : Enumeration M) (extra : List E) (a b : E → O) :
    (extra.flatMap (fun e => s.values.map (fun m => (e, p.observe (a e) m)))).Perm
      (extra.flatMap (fun e => s.values.map (fun m => (e, p.observe (b e) m)))) := by
  induction extra with
  | nil => exact List.Perm.refl _
  | cons e es ih =>
    rw [List.flatMap_cons, List.flatMap_cons]
    apply List.Perm.append _ ih
    simpa only [List.map_map, Function.comp_def] using
      (p.same_law s (a e) (b e)).map (Prod.mk e)

/-- Marginal equality of counts with an independent extra draw. -/
theorem Projection.extra_count [DecidableEq O] (s : Enumeration M) (extra : List E)
    (a b : E → O) (x y : O) :
    (extra.flatMap (fun e => s.values.map (p.observe (a e)))).count x =
      (extra.flatMap (fun e => s.values.map (p.observe (b e)))).count y := by
  induction extra with
  | nil => rfl
  | cons e es ih =>
    rw [List.flatMap_cons, List.flatMap_cons, List.count_append, List.count_append,
      p.equal_count s (a e) (b e) x y, ih]

end Additive
end UniformMask
