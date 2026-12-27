import Std

/-!
Cost of evaluating three complete binary trees literally with the
three-row permutation gate. This is specific to the current layout.
Shared internal nodes of each tree are evaluated only once.
-/
namespace TreeCost

/-- One ordered join at each internal node. -/
def tree (leaf : Nat) : Nat → Nat
  | 0 => leaf
  | d + 1 => 2 * tree leaf d + 3

theorem vertices (leaf d : Nat) :
    tree leaf d + 3 = (leaf + 3) * 2^d := by
  induction d with
  | zero => simp [tree]
  | succ d ih =>
    rw [tree, Nat.pow_succ, ← Nat.mul_assoc, ← ih]
    omega

def phase (width d : Nat) := tree (3 * ((width + 7) / 8)) d

def parent (rowsLog : Nat) :=
  phase 40 (rowsLog+8) + phase 11 (rowsLog+8) + phase 33 (rowsLog+8)

theorem exactRows (n : Nat) : parent n + 9 = 11520 * 2^n := by
  have h (k : Nat) := vertices k (n+8)
  unfold parent phase
  have a := h 15
  have b := h 6
  rw [Nat.pow_add] at a b
  change tree 15 (n+8) + tree 6 (n+8) + tree 15 (n+8) + 9 = _
  omega

/-- At fixed packing and expansion, enlarging even a single slot's
    circuit cannot yield a recursive fixed point with these gadgets. -/
theorem noRoom (n : Nat) : 2^n < parent n := by
  have := exactRows n
  have pos : 0 < 2^n := Nat.pow_pos (by decide)
  omega

theorem two : parent 15 = 377487351 ∧ 2 * parent 15 = 754974702 ∧
    2^29 < 2 * parent 15 ∧ 2 * parent 15 ≤ 2^30 := by
  have := exactRows 15
  omega

#print axioms vertices
#print axioms exactRows
#print axioms noRoom
#print axioms two
end TreeCost
