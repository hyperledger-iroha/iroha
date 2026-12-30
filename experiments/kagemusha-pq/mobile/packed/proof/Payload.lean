import Nodes

/-! One four-lane group. Lane zero is replaced by an interpolated
difference. Lanes 1, 2 and 3 remain the specified payload differences. -/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

def Rows (n : Nat) (p : Coeff E) (rs : List E) :=
  ∀ y, y ∈ rs → eval (4*n) p y = 0

def Lanes (n : Nat) (p : Coeff E) (z : E) :=
  ∀ j, j < 4 → eval n (slice 4 p j) z = 0

def replaceZero (p : Columns E) (u : Coeff E) : Columns E :=
  fun j => if j = 0 then u else p j

theorem replace_eval (p : Columns E) (u : Coeff E) (n : Nat) (y : E) :
    eval (4*n) (pack 4 (replaceZero p u)) y =
      eval (4*n) (pack 4 p) y - eval n (p 0) (y^4) + eval n u (y^4) := by
  rw [packed_eval,packed_eval]
  have hi : tail (values n (replaceZero p u) (y^4)) 1 = tail (values n p (y^4)) 1 := by
    funext i
    unfold tail values replaceZero
    rw [if_neg (by omega)]
  rw [head_eval 3,head_eval 3,hi]
  unfold values replaceZero
  rw [if_pos rfl]
  grind

theorem base_pack (s : Conjugation E) (p : Columns E) (bp : ∀ j, j < 4 → Base s (p j)) :
    Base s (pack 4 p) := fun i => bp (i%4) (by omega) (i/4)

theorem base_slice (s : Conjugation E) (p : Coeff E) (bp : Base s p) (j : Nat) :
    Base s (slice 4 p j) := fun i => bp (4*i+j)

theorem conjugate_lanes (s : Conjugation E) (p : Coeff E) (n : Nat) (bp : Base s p)
    (z : E) (hz : Lanes n p z) : Lanes n p (s.σ z) := by
  intro j hj
  rw [← conjugate_eval s _ _ _ (base_slice s p bp j),hz j hj,s.zero]

/-- The bound includes the two slots for each protected point and its
conjugate. The payload conditions are exactly zero differences of claims. -/
theorem payload (s : Conjugation E) (rs zs : List E) (n : Nat) (p : Columns E)
    (size : rs.length+2*zs.length ≤ n)
    (base : ∀ y, y ∈ rs → s.σ y = y)
    (distinct : (rs.map (fun y => y^4)).Nodup)
    (nonbase : ∀ z, z ∈ zs → s.σ z ≠ z)
    (bound : Narrow 4 n p) (hp : ∀ j, j < 4 → Base s (p j))
    (claims : ∀ z, z ∈ zs → ∀ j, 0 < j → j < 4 → eval n (p j) z = 0) :
    ∃ u, Bound n u ∧ Base s u ∧
      let a := pack 4 (replaceZero p u)
      Bound (4*n) a ∧ Base s a ∧ Rows n a rs ∧
        (∀ z, z ∈ zs → Lanes n a z) ∧
        (∀ j, 0 < j → j < 4 → slice 4 a j = p j) := by
  let f := fun y => eval n (p 0) (y^4) - eval (4*n) (pack 4 p) y
  have hf (y : E) (hy : y ∈ rs) : s.σ (f y) = f y := by
    unfold f
    rw [sub,conjugate_eval s _ _ _ (hp 0 (by decide)),conjugate_eval s _ _ _ (base_pack s p hp),
      power,base y hy]
  obtain ⟨u,b,h,zero,rows⟩ := protected_rows s rs zs f base distinct hf nonbase
  have bu : Bound n u := fun k hk => b k (Nat.le_trans size hk)
  refine ⟨u,bu,h,packed_bound 4 n (by decide) _ ?_,base_pack s _ ?_,?_,?_,?_⟩
  · intro j hj
    unfold replaceZero
    split
    · exact bu
    · exact bound j hj
  · intro j hj
    unfold replaceZero
    split
    · exact h
    · exact hp j hj
  · intro y hy
    rw [replace_eval, widen _ _ _ _ b size,rows y hy]
    unfold f
    grind
  · intro z hz j hj
    rw [slice_pack _ _ _ hj,replaceZero]
    split
    · rw [widen _ _ _ _ b size,zero z hz]
    · exact claims z hz j (by omega) hj
  · intro j lo hi
    rw [slice_pack _ _ _ hi,replaceZero,if_neg (by omega)]

end FourLane
