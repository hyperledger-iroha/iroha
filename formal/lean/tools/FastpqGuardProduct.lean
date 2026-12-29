import FastpqGuardMulOps

/-! The product accumulators use MUL and UMULH in different orders
to overlap the low and high additions. Each row below follows the
order of the five ADDS/ADC operands in the linked instructions. -/
namespace Fastpq.Security.GuardProduct
open StrictField (Fp Limbs B Loose Wide)
open GuardRound (arm pair plus_eq propagated finished)
open GuardMulOps (CPU execute output)
set_option maxRecDepth 32768
set_option maxHeartbeats 1600000

/-- The terms in each row are nonnegative. Its upper bound therefore
also bounds every intermediate sum in that row. -/
theorem five_eq {a b c d e : Nat} (h : a+b+c+d+e ≤ 700*B*B) :
    GuardMulOps.five arm (pair a) (pair b) (pair c) (pair d) (pair e) =
      pair (a+b+c+d+e) := by
  have fit := Nat.lt_of_le_of_lt h (show 700*B*B < 2^128 by decide)
  rw [GuardMulOps.five,plus_eq _ _ (by omega),plus_eq _ _ (by omega),
    plus_eq _ _ (by omega),plus_eq _ _ fit]

def sums (x y : Limbs) : Limbs :=
  ⟨y.b*19*x.e + y.a*x.a + y.c*19*x.d + y.d*19*x.c + y.e*19*x.b,
   y.b*x.a + y.a*x.b + y.c*19*x.e + y.d*19*x.d + y.e*19*x.c,
   y.b*x.b + y.a*x.c + y.c*x.a + y.d*19*x.e + y.e*19*x.d,
   y.b*x.c + y.a*x.d + y.c*x.b + y.d*x.a + y.e*19*x.e,
   y.b*x.d + y.a*x.e + y.c*x.c + y.d*x.b + y.e*x.a⟩

theorem sums_eq (x y : Limbs) : sums x y = StrictField.products x y := by
  simp only [sums,StrictField.products,Limbs.mk.injEq]
  grind

theorem rows_eq (x y : Limbs) (h : Loose y) (w : Wide (StrictField.products x y)) :
    GuardMulOps.rows arm x y = GuardRound.split (StrictField.products x y) := by
  have factor {v : Nat} (b : v ≤ 3*B) : arm.mul v 19 = v*19 :=
    Nat.mod_eq_of_lt (by unfold B at b; omega)
  have p (a b : Nat) : GuardRound.product arm a b = pair (a*b) := rfl
  obtain ⟨_,b,c,d,e⟩ := h
  rw [← sums_eq] at w ⊢
  obtain ⟨f,g,i,j,k⟩ := w.1
  simp only [GuardMulOps.rows,factor b,factor c,factor d,factor e,p]
  simp only [sums] at f g i j k
  rw [five_eq f,five_eq g,five_eq i,five_eq j,five_eq k]
  rfl

theorem projected (x y : Limbs) (hx : Loose x) (hy : Loose y) (s : CPU) :
    output (execute arm x y s) = StrictField.times x y := by
  have w := StrictField.product_bounds hx hy
  have fit := StrictField.carry_wide w
  rw [GuardMulOps.executed,GuardMulOps.multiply,rows_eq x y hy w,propagated _ fit,finished _ fit]
  rfl

def initial : CPU := ⟨⟨fun _ => 0,0⟩,fun _ => 0,0,0⟩

def run (x y : Fp) : Fp :=
  ⟨output (execute arm x.raw y.raw initial),by
    have hx := StrictField.relax x.tight
    have hy := StrictField.relax y.tight
    rw [projected _ _ hx hy]
    exact (StrictField.times_eq hx hy).1⟩

theorem correct (x y : Fp) : run x y = FiatPoint.mul x y := by
  rw [FiatPoint.mul_eq,run,StrictField.mulF]
  congr 1
  exact projected _ _ (StrictField.relax x.tight) (StrictField.relax y.tight) initial

structure Checked : Prop where
  linked : GuardMulOps.Linked
  saved : ∀ x y s, let t := execute arm x y s
    t.cpu.r 8 = s.cpu.r 8 ∧ t.cpu.r 19 = s.cpu.r 19 ∧ t.cpu.r 20 = s.cpu.r 20
  output : ∀ x y, Loose x → Loose y → ∀ s,
    GuardMulOps.output (execute arm x y s) = StrictField.times x y
  agrees : ∀ x y, run x y = FiatPoint.mul x y

theorem checked : Checked :=
  ⟨GuardMulOps.sites,GuardMulOps.preserved arm,projected,correct⟩

end Fastpq.Security.GuardProduct
