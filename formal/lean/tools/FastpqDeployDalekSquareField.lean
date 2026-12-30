import FastpqDeployDalekSquareCode
import FastpqDeployDalekProduct

/-! The machine's truncated MUL/UMULH pairs, compare-based carries and
shifted additions yield the exact five folded coefficients of a square.
The precondition allows all five limbs to reach 3⋅2^51. -/
namespace Fastpq.Security.DeployDalekSquare
open DeployDalekMachine (State size)
open DeployDalekCalls (body)
open StrictField (Limbs B Bound Wide Loose value)
open DeployDalekStep (column a64)
open GuardRound (product Rows plus propagate arm pair Pair split pass)
set_option maxRecDepth 18000
set_option maxHeartbeats 1200000

private theorem plusWord (x y : Nat) (a : x < size) (b : y < size) :
    raw.adds x y = arm.adds x y := by
  unfold size at a b
  simp only [raw,arm,WideLimbs.adcs,Nat.add_zero,Nat.mod_eq_of_lt b,size,Prod.mk.injEq,true_and]
  by_cases t : 2^64 ≤ x + y
  · simp only [t,decide_true,Bool.toNat_true];omega
  · simp only [t,decide_false,Bool.toNat_false];omega

private theorem pairOf (x y : Nat) (small : x*y < 2^128) :
    product raw.toALU x y = pair (x*y) := by
  have ok : x*y/size < size := by unfold size;omega
  exact Prod.ext rfl (Nat.mod_eq_of_lt ok)

private theorem plusPair (a b : Nat) :
    plus raw.toALU (pair a) (pair b) = plus arm (pair a) (pair b) := by
  have low (x : Nat) : (pair x).1 < size := Nat.mod_lt _ (by decide)
  simp only [plus,plusWord _ _ (low a) (low b)]
  rfl

theorem foldedColumn (a b c d e f : Nat) (bound : a*b+2*(c*d+e*f) ≤ 700*B*B) :
    column raw false (product raw.toALU a b) (product raw.toALU c d)
      (product raw.toALU e f) = pair (a*b+2*(c*d+e*f)) := by
  have lt : a*b+2*(c*d+e*f) < 2^128 := Nat.lt_of_le_of_lt bound (by decide)
  rw [pairOf _ _ (by omega),pairOf _ _ (by omega),pairOf _ _ (by omega)]
  apply Eq.trans _ (DeployDalekStep.column_eq false _ _ _ bound)
  have doubled (x : Nat) : raw.twice x < size := Nat.mod_lt _ (by decide)
  have low : (pair (a*b)).1 < size := Nat.mod_lt _ (by decide)
  simp only [column,plusPair,plusWord _ _ low (doubled _)]
  rfl

def sums (x : Limbs) : Limbs :=
  ⟨x.a*x.a+2*(x.b*(x.e*19)+x.c*(x.d*19)),
   x.d*19*x.d+2*(x.a*x.b+x.c*(x.e*19)),
   x.b*x.b+2*(x.a*x.c+x.d*19*x.e),
   x.e*19*x.e+2*(x.a*x.d+x.b*x.c),
   x.c*x.c+2*(x.a*x.e+x.b*x.d)⟩

theorem sums_eq (x : Limbs) : sums x = StrictField.squares x := by
  simp only [sums,StrictField.squares,Limbs.mk.injEq]
  grind

theorem columns_eq (x : Limbs) (h : Loose x) (w : Wide (StrictField.squares x)) :
    columns raw x 19 = split (StrictField.squares x) := by
  obtain ⟨_,_,_,d,e⟩ := h
  have scale (n : Nat) (b : n ≤ 3*B) : raw.mul n 19 = n*19 :=
    Nat.mod_eq_of_lt (by unfold B at b;omega)
  rw [← sums_eq] at w ⊢
  obtain ⟨f,g,i,j,k⟩ := w.1
  simp only [columns,scale _ d,scale _ e]
  simp only [sums] at f g i j k
  rw [foldedColumn _ _ _ _ _ _ f,foldedColumn _ _ _ _ _ _ g,
    foldedColumn _ _ _ _ _ _ i,foldedColumn _ _ _ _ _ _ j,foldedColumn _ _ _ _ _ _ k]
  rfl

private theorem passWord (x y : Pair) (low : y.1 < size) :
    pass raw.toALU x y = pass arm x y := by
  have ext : raw.extr x.2 x.1 < size := Nat.mod_lt _ (by decide)
  simp only [pass,plusWord _ _ low ext]
  rfl

private theorem propagateWords (x : Limbs) :
    propagate raw.toALU (split x) = propagate arm (split x) := by
  have low (i : Nat) : (pair i).1 < size := Nat.mod_lt _ (by decide)
  simp only [propagate,split,passWord _ _ (low _)]

theorem exactLimbs {x : Limbs} (h : Loose x) :
    round raw x 19 = DeployDalekStep.square x := by
  have w := StrictField.product_bounds h h
  rw [← StrictField.squares_exact] at w
  have fit := StrictField.carry_wide w
  rw [round,columns_eq x h w,propagateWords,GuardRound.propagated _ fit]
  exact DeployDalekStep.finished _ fit

theorem square_loose {x : Limbs} (h : Loose x) :
    Loose (DeployDalekStep.square x) := by
  have eq := DeployDalekProduct.exactLimbs h h
  rw [← StrictField.squares_exact] at eq
  have out := DeployDalekProduct.loose x x
  rw [eq] at out
  exact out

theorem square_value {x : Limbs} (h : Loose x) :
    value (DeployDalekStep.square x) = SignatureInput.square (value x) := by
  rw [value,DeployDalekStep.square_eval]
  exact (StrictField.sq_eq h).2

theorem iteration (s : State) (width : s.g.size = 32) (factor : s.x 9 = 19)
    (bound : Loose (limbs s)) :
    limbs (body s) = DeployDalekStep.square (limbs s) := by
  rw [executed s width,factor,exactLimbs bound]

#print axioms foldedColumn
#print axioms sums_eq
#print axioms columns_eq
#print axioms exactLimbs
#print axioms square_loose
#print axioms square_value
#print axioms iteration
end Fastpq.Security.DeployDalekSquare
