import Std

/-!
Communication for one fixed sumcheck encoding. On an axis of arity a
the encoding reserves slots through degree 2*(a-1) for the product of
two interpolants, then omits one coefficient. It transmits the remaining
slots at a fixed width, even if their values vanish. This count excludes
commitments, opening data, challenges and framing. It does not apply to
other encodings or prove any security or feasibility statement.
-/
namespace Gap.ArityBound

def valid (axes : List Nat) := ∀ a ∈ axes, 2 ≤ a

/-- Number of positions in the Cartesian domain, including padding. -/
def capacity : List Nat → Nat
  | [] => 1
  | a :: rest => a * capacity rest

def excess (axes : List Nat) := (axes.map fun a => a-1).sum

def elements (axes : List Nat) := (axes.map fun a => (2*(a-1)+1)-1).sum

def bytes (axes : List Nat) (width : Nat) := elements axes * width

private theorem successor (n : Nat) : n+1 ≤ 2^n := by
  induction n with
  | zero => exact Nat.le_refl 1
  | succ n ih =>
    rw [Nat.pow_succ]
    omega

theorem one_axis (a : Nat) (ha : 2 ≤ a) : a ≤ 2^(a-1) := by
  have h := successor (a-1)
  omega

/-- The product of arities is at most two raised to the sum of
    the excess arities. This includes the empty list. -/
theorem product_bound (axes : List Nat) (ha : valid axes) :
    capacity axes ≤ 2^excess axes := by
  induction axes with
  | nil => exact Nat.le_refl 1
  | cons a rest ih =>
    have head := ha a (by simp)
    have tail : valid rest := fun b hb => ha b (List.mem_cons_of_mem a hb)
    have h : excess (a :: rest) = (a-1)+excess rest := by
      simp only [excess,List.map_cons,List.sum_cons]
    rw [capacity,h,Nat.pow_add]
    exact Nat.mul_le_mul (one_axis a head) (ih tail)

theorem element_count (axes : List Nat) : elements axes = 2*excess axes := by
  induction axes with
  | nil => rfl
  | cons a rest ih =>
    simp only [elements,excess,List.map_cons,List.sum_cons] at ih ⊢
    omega

/-- Crossing a power of two forces two more transmitted elements. -/
theorem crossing (axes : List Nat) (ha : valid axes) (k : Nat)
    (covers : 2^k < capacity axes) : 2*(k+1) ≤ elements axes := by
  have h : k < excess axes := by
    apply Nat.lt_of_not_ge
    intro small
    have bound := Nat.le_trans (product_bound axes ha)
      (Nat.pow_le_pow_right (by decide : 2 > 0) small)
    exact Nat.not_lt_of_ge bound covers
  rw [element_count]
  omega

/-- Fixed private classes, support additions and the 29 offset words. -/
def count : Nat := 458463 + 456 + 29

/-- Remaining communication after the 192 bytes of masked cubics. -/
def available : Nat := 498 - 192

theorem dimensions :
    count = 458948 ∧ 2^18 < count ∧ count ≤ 2^19 ∧ available = 306 := by
  decide

theorem floor38 (axes : List Nat) (ha : valid axes) (fits : count ≤ capacity axes) :
    38 ≤ elements axes :=
  crossing axes ha 18 (Nat.lt_of_lt_of_le dimensions.2.1 fits)

theorem widths (axes : List Nat) (ha : valid axes) (fits : count ≤ capacity axes) :
    304 ≤ bytes axes 8 ∧
    608 ≤ bytes axes 16 ∧ available < bytes axes 16 ∧
    1216 ≤ bytes axes 32 ∧ available < bytes axes 32 := by
  have n := floor38 axes ha fits
  unfold available bytes
  omega

/-- Nineteen binary axes attain the floor for these counts. At eight
    bytes per element two bytes remain for everything beyond the slots. -/
theorem binary :
    let axes := List.replicate 19 2
    valid axes ∧ count ≤ capacity axes ∧ elements axes = 38 ∧
    bytes axes 8 = 304 ∧ available - bytes axes 8 = 2 ∧
    bytes axes 16 = 608 ∧ bytes axes 32 = 1216 := by
  refine ⟨?_,?_⟩
  · intro a ha
    have eq := (List.mem_replicate.mp ha).2
    omega
  · decide +kernel

/-- The uncompressed physical table has 20 binary axes. With this
    particular encoding even eight-byte slots exceed the allowance. -/
theorem physical (axes : List Nat) (ha : valid axes) (fits : 2^20 ≤ capacity axes) :
    40 ≤ elements axes ∧ 320 ≤ bytes axes 8 ∧ available < bytes axes 8 ∧
    640 ≤ bytes axes 16 ∧ 1280 ≤ bytes axes 32 := by
  have sz : 2^19 < capacity axes := Nat.lt_of_lt_of_le (by decide : 2^19 < 2^20) fits
  have n := crossing axes ha 19 sz
  unfold available bytes
  omega

/-- Count each live coefficient once, embedding Y into the quadratic field.
    Even leaving out the zero block still crosses 2^21 positions. -/
theorem stack (axes : List Nat) (ha : valid axes) (fits : 3*2^20 ≤ capacity axes) :
    44 ≤ elements axes ∧ 352 ≤ bytes axes 8 ∧ available < bytes axes 8 ∧
    704 ≤ bytes axes 16 ∧ 1408 ≤ bytes axes 32 := by
  have sz : 2^21 < capacity axes := Nat.lt_of_lt_of_le (by decide : 2^21 < 3*2^20) fits
  have n := crossing axes ha 21 sz
  unfold available bytes
  omega

end Gap.ArityBound

#print axioms Gap.ArityBound.one_axis
#print axioms Gap.ArityBound.product_bound
#print axioms Gap.ArityBound.element_count
#print axioms Gap.ArityBound.crossing
#print axioms Gap.ArityBound.dimensions
#print axioms Gap.ArityBound.floor38
#print axioms Gap.ArityBound.widths
#print axioms Gap.ArityBound.binary

#print axioms Gap.ArityBound.physical
#print axioms Gap.ArityBound.stack
