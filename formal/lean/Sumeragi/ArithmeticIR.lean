import Std

/-! Unsigned scalar LLVM operations occurring in the extracted Sumeragi arithmetic.
A successful evaluation returns the word's unsigned interpretation. Missing or
out-of-domain arguments, undefined division, poison from a violated unsigned
no-wrap flag, and violated range attributes all produce `none`. Widths agree at
every instruction by construction. Extraction rejects unsupported control flow. -/

namespace Sumeragi.ArithmeticIR

inductive Expr : Nat → Type where
  | arg (index : Nat) : Expr w
  | lit (value : Nat) : Expr w
  | usubSat (x y : Expr w) : Expr w
  | uaddSat (x y : Expr w) : Expr w
  | udiv (x y : Expr w) : Expr w
  | sub (nuw : Bool) (x y : Expr w) : Expr w
  | umin (x y : Expr w) : Expr w
  | zext (x : Expr src) : Expr dest
  | trunc (nuw : Bool) (x : Expr src) : Expr dest
  | range (lo hi : Nat) (x : Expr w) : Expr w
  deriving Repr

/-- Unsigned word evaluation for the supported LLVM fragment. Each intermediate
is bounded by its width. Extracted ranges are nonempty, unsigned and nonwrapping. -/
def Expr.eval {w : Nat} (e : Expr w) (args : List Nat) : Option Nat :=
  match e with
  | .arg i => do
      let n ← args[i]?
      if n < 2^w then some n else none
  | .lit n => if n < 2^w then some n else none
  | .usubSat a b => return (← a.eval args) - (← b.eval args)
  | .uaddSat a b => return min (2^w - 1) ((← a.eval args) + (← b.eval args))
  | .udiv a b => do
      let x ← a.eval args
      let y ← b.eval args
      if y = 0 then none else some (x / y)
  | .sub nuw a b => do
      let x ← a.eval args
      let y ← b.eval args
      if y ≤ x then some (x - y)
      else if nuw then none else some (2^w + x - y)
  | .umin a b => return min (← a.eval args) (← b.eval args)
  | @zext src _ a => if src < w then a.eval args else none
  | @trunc src _ nuw a => do
      let x ← a.eval args
      if w < src then
        if nuw && decide (2^w ≤ x) then none else some (x % 2^w)
      else none
  | .range lo hi a => do
      let x ← a.eval args
      if lo ≤ x ∧ x < hi then some x else none

/-- Successful evaluations always denote genuine unsigned machine words of the
result width, including the wrapping and saturating operations. -/
theorem Expr.eval_lt {w} (e : Expr w) (args : List Nat) {n : Nat}
    (h : e.eval args = some n) : n < 2^w := by
  induction e generalizing n with
  | arg i =>
    cases hx : args[i]? <;> simp [eval, hx] at h
    omega
  | lit x =>
    simp [eval] at h
    omega
  | usubSat a b ia ib =>
    cases ha : a.eval args <;> cases hb : b.eval args <;> simp [eval, ha, hb] at h
    have := ia ha
    omega
  | @uaddSat width a b ia ib =>
    cases ha : a.eval args <;> cases hb : b.eval args <;> simp [eval, ha, hb] at h
    have := Nat.two_pow_pos width
    omega
  | udiv a b ia ib =>
    cases ha : a.eval args <;> cases hb : b.eval args <;> simp [eval, ha, hb] at h
    obtain ⟨_, rfl⟩ := h
    exact Nat.lt_of_le_of_lt (Nat.div_le_self ..) (ia ha)
  | sub nuw a b ia ib =>
    cases ha : a.eval args <;> cases hb : b.eval args <;> simp [eval, ha, hb] at h
    have := ia ha
    have := ib hb
    split at h <;> simp_all <;> omega
  | umin a b ia ib =>
    cases ha : a.eval args <;> cases hb : b.eval args <;> simp [eval, ha, hb] at h
    have := ia ha
    omega
  | zext a ia =>
    simp only [eval] at h
    split at h
    · exact Nat.lt_trans (ia h) (Nat.pow_lt_pow_right (by decide) ‹_ < _›)
    · contradiction
  | @trunc src dest nuw a ia =>
    cases ha : a.eval args <;> simp [eval, ha] at h
    obtain ⟨_, _, rfl⟩ := h
    exact Nat.mod_lt _ (Nat.two_pow_pos dest)
  | range lo hi a ia =>
    cases ha : a.eval args <;> simp [eval, ha] at h
    obtain ⟨_, rfl⟩ := h
    exact ia ha

-- Boundary controls for poison propagation and modular subtraction.
example : (Expr.sub true (.lit 0) (.lit 1) : Expr 8).eval [] = none := by decide
example : (Expr.sub false (.lit 0) (.lit 1) : Expr 8).eval [] = some 255 := by decide
example : (Expr.udiv (.lit 1) (.lit 0) : Expr 32).eval [] = none := by decide
example : (Expr.trunc true (.lit 256 : Expr 32) : Expr 8).eval [] = none := by decide
example : (Expr.range 0 4 (.lit 4) : Expr 32).eval [] = none := by decide
example : (Expr.uaddSat (.lit 255) (.lit 1) : Expr 8).eval [] = some 255 := by decide

end Sumeragi.ArithmeticIR
