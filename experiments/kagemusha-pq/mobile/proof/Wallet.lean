import Identity

/-!
The concrete 128-column arrangement of the 15-bit wallet profiles. Each
table is a fixed mathematical input. Authentication of these inputs and
correct field embedding are external premises.
-/
namespace Joint
open Lean.Grind Terminal Terminal.Columns
variable {F : Type u} [Field F] {n : Nat}

structure Oracles (F : Type u) (n : Nat) where
  fixedSigma : Fin 47 → Columns F n
  wire : Fin 53 → Columns F n
  products : Fin 10 → Columns F n
  quotient : Fin 16 → Columns F n

/-- The 126 local FRI columns, then the two rotated Z columns.
Values outside the 128 specified slots never enter a sum. -/
def reference (b : Oracles F n) (g : F) : Table F n := fun j =>
  if h : j < 47 then b.fixedSigma ⟨j,h⟩
  else if h : j < 100 then b.wire ⟨j-47,by omega⟩
  else if h : j < 110 then b.products ⟨j-100,by omega⟩
  else if h : j < 126 then b.quotient ⟨j-110,by omega⟩
  else twist 1 g (b.products ⟨(j-126)%2,by omega⟩)

theorem ref_fixed (b : Oracles F n) (g : F) (i : Fin 47) :
    reference b g i.val = b.fixedSigma i := by
  unfold reference
  rw [dif_pos i.isLt]

theorem ref_wire (b : Oracles F n) (g : F) (i : Fin 53) :
    reference b g (47+i.val) = b.wire i := by
  unfold reference
  rw [dif_neg (by omega), dif_pos (by omega)]
  congr 1
  exact Fin.ext (by simp)

theorem ref_products (b : Oracles F n) (g : F) (i : Fin 10) :
    reference b g (100+i.val) = b.products i := by
  unfold reference
  rw [dif_neg (by omega), dif_neg (by omega), dif_pos (by omega)]
  congr 1
  exact Fin.ext (by simp)

theorem ref_quotient (b : Oracles F n) (g : F) (i : Fin 16) :
    reference b g (110+i.val) = b.quotient i := by
  unfold reference
  rw [dif_neg (by omega), dif_neg (by omega), dif_neg (by omega), dif_pos (by omega)]
  congr 1
  exact Fin.ext (by simp)

theorem ref_shifted (b : Oracles F n) (g : F) (i : Fin 2) :
    reference b g (126+i.val) =
      twist 1 g (b.products ⟨i.val,by omega⟩) := by
  unfold reference
  rw [dif_neg (by omega), dif_neg (by omega), dif_neg (by omega), dif_neg (by omega)]
  apply congrArg (twist (1:F) g)
  apply congrArg b.products
  apply Fin.ext
  show (126+i.val-126)%2 = i.val
  rw [show 126+i.val-126 = i.val by omega, Nat.mod_eq_of_lt i.isLt]

theorem rotated_cell (b : Oracles F n) (g : F) (i : Fin 2) (k : Nat) (hk : k < 2^n) :
    coeff (reference b g (126+i.val)) k = g^k * coeff (reference b g (100+i.val)) k := by
  rw [ref_shifted, coeff_twist _ _ _ _ hk, ref_products b g ⟨i.val,by omega⟩]
  grind

/-- Raw FRI claims before any change of basis. The shifted claims are
evaluations at g*z of the same first two product polynomials. -/
structure Authenticated (b : Oracles F n) (g z : F) (y : Nat → F) : Prop where
  fixedSigma : ∀ i : Fin 47, y i.val = eval z (b.fixedSigma i)
  wire : ∀ i : Fin 53, y (47+i.val) = eval z (b.wire i)
  products : ∀ i : Fin 10, y (100+i.val) = eval z (b.products i)
  quotient : ∀ i : Fin 16, y (110+i.val) = eval z (b.quotient i)
  shifted : ∀ i : Fin 2, y (126+i.val) = eval (g*z) (b.products ⟨i.val,by omega⟩)

theorem raw_eval (b : Oracles F n) (g z : F) (y : Nat → F)
    (h : Authenticated b g z y) (j : Nat) (hj : j < 128) :
    y j = eval z (reference b g j) := by
  by_cases a : j < 47
  · rw [ref_fixed b g ⟨j,a⟩]
    exact h.fixedSigma ⟨j,a⟩
  by_cases c : j < 100
  · let i : Fin 53 := ⟨j-47,by omega⟩
    rw [show j = 47+i.val by dsimp [i];omega, ref_wire, h.wire]
  by_cases d : j < 110
  · let i : Fin 10 := ⟨j-100,by omega⟩
    rw [show j = 100+i.val by dsimp [i];omega, ref_products, h.products]
  by_cases e : j < 126
  · let i : Fin 16 := ⟨j-110,by omega⟩
    rw [show j = 110+i.val by dsimp [i];omega, ref_quotient, h.quotient]
  · let i : Fin 2 := ⟨j-126,by omega⟩
    rw [show j = 126+i.val by dsimp [i];omega, ref_shifted, rotation, h.shifted]
    grind

/-- The full coefficient criterion explicitly includes all 4,194,304 cells. -/
theorem wallet_cells (p : Table F 15) (b : Oracles F 15) (g : F) :
    Identical 7 p (reference b g) ↔
      ∀ j, j < 128 → ∀ k, k < 32768 → coeff (p j) k = coeff (reference b g j) k := by
  rw [coefficient_identity]
  constructor
  · intro h j hj k _
    rw [h j hj]
  · intro h j hj
    exact coeff_ext _ _ (h j hj)

/-- The argument uses a common scale even on the two shifted columns.
The weight vector may be any public vector, including the combination of
the ten projections. Its value does not change the folded y coordinate. -/
theorem wallet_check (p : Table F 15) (b : Oracles F 15) (g z : F) (rs : List F)
    (y w flat : Nat → F) (answer : F)
    (width : rs.length = 7)
    (valid : squarePow z 15 ≠ 1)
    (layout : ∀ j, j < 128 → ∀ k, k < 32768 → flat (k + 32768*j) = coeff (p j) k)
    (verified : answer = blend (rowPoint z 15 ++ rs) flat)
    (opened : Authenticated b g z y) :
    (rowPoint z 15 ++ rs).length = 22 ∧
    (∃ last, rs.foldl next ((List.range 128).map (fun j => (w j,y j))) =
      [(last, blend rs y)]) ∧
    scale z 15 * (answer - blend rs y / scale z 15) =
      discrepancy p (reference b g) z rs ∧
    (answer = blend rs y / scale z 15 ↔ discrepancy p (reference b g) z rs = 0) := by
  have count : 2^rs.length = 128 := by rw [width]
  have folded := fold_blend rs w y
  rw [count] at folded
  have linked : answer = jointAnswer p z rs := by
    rw [verified]
    apply flat_joint
    rw [count]
    exact layout
  have evaluated : ∀ j, j < 2^rs.length → y j = eval z (reference b g j) := by
    rw [count]
    exact raw_eval b g z y opened
  refine ⟨?_, folded, pointwise _ _ _ _ _ _ valid linked evaluated⟩
  rw [List.length_append, rowPoint_length, width]

/-- Positive direction from formal coefficient identity to agreement
for any valid z and any selector of the required dimension. -/
theorem complete (p q : Table F n) (z : F) (rs : List F) (y : Nat → F) (answer : F)
    (valid : squarePow z n ≠ 1)
    (verified : answer = jointAnswer p z rs)
    (opened : ∀ j, j < 2^rs.length → y j = eval z (q j))
    (same : Identical rs.length p q) :
    answer = blend rs y / scale z n := by
  apply (pointwise p q z rs y answer valid verified opened).2.mpr
  rw [discrepancy_eval, blend_sub]
  have e : blend rs (fun j => eval z (p j)) = blend rs (fun j => eval z (q j)) := by
    apply total_congr
    intro j hj
    dsimp only
    rw [(coefficient_identity rs.length p q).mp same j hj]
  rw [e]
  grind

end Joint
