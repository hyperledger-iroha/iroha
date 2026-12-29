import Hybrid

/-!
Reindexing each matrix row by a permutation preserves the counting
premise, including when the permutation varies with the public matrix.
-/
namespace Counting
variable {A Y I Z : Type}

theorem permSum {s t : List Y} (p : s.Perm t) (f : Y → Int) :
    sum s f = sum t f := by
  induction p with
  | nil => rfl
  | cons y _ ih => rw [sum,sum,ih]
  | swap y z l => simp only [sum];omega
  | trans _ _ h k => exact h.trans k

theorem reindex (s : List Y) (g : Y → Y) (p : (s.map g).Perm s) (f : Y → Int) :
    sum s (fun y => f (g y)) = sum s f := by
  rw [←mapped]
  exact permSum p f

variable {mat : List A} {ys : List Y} {n : Int}
def translated (h : Family mat ys n) (g : A → Y → Y)
    (perm : ∀ a, (ys.map (g a)).Perm ys) : Family mat ys n where
  c a y := h.c a (g a y)
  nn a y := h.nn a (g a y)
  total a := (reindex ys (g a) (perm a) (h.c a)).trans (h.total a)
  collision := by
    have e : energy (cross mat ys Prod.mk) (fun p => h.c p.1 (g p.1 p.2)) =
        energy (cross mat ys Prod.mk) (fun p => h.c p.1 p.2) := by
      unfold energy
      rw [product,product]
      apply cong
      intro a
      exact reindex ys (g a) (perm a) (fun y => h.c a y * h.c a y)
    unfold Collision
    rw [e]
    exact h.collision

theorem via (s : List A) (f g u : A → Int) : dist s f g ≤ dist s f u + dist s g u := by
  unfold dist
  rw [←add]
  apply mono
  intro a
  unfold mag
  split <;> split <;> split <;> omega

set_option exponentiation.threshold 10000
def draws : Int := 2^9216
def factor : Int := 2^512

theorem fieldSpace : ((2:Int)^64 - 2^32 + 1)^128 ≤ 2^8192 := by decide

theorem ratio {m : Int} (mm : m ≤ 2^8192) : factor*factor*(m-1) ≤ draws := by
  have t := Int.mul_le_mul_of_nonneg_left (show m-1 ≤ 2^8192 by omega) (sqNN factor)
  exact Int.le_trans t (by decide)

theorem normalize1024 {x d : Int} (h : factor*x ≤ 1024*d) : 2^502*x ≤ d := by
  have e : factor = 1024 * 2^502 := by decide
  rw [e,Int.mul_assoc] at h
  omega

theorem normalizePair {x y z d : Int} (t : x ≤ y+z) (a : 2^502*y ≤ d) (b : 2^502*z ≤ d) :
    2^501*x ≤ d := by
  have h := Int.mul_le_mul_of_nonneg_left t (show (0 : Int) ≤ 2^502 by decide)
  have e : (2 : Int)^502 = 2 * 2^501 := by decide
  rw [Int.mul_add,e,Int.mul_assoc] at h
  rw [e,Int.mul_assoc] at a b
  omega

variable (h g : I → Family mat ys draws)
variable (is : List I) (count : size is = 1024) (width : size ys ≤ 2^8192)
include count width

theorem vsUniform :
    2^502 * dist (prefixes mat ys is) (real h is) (ideal draws is) ≤ denom mat ys draws is := by
  have e := prefixBound h (by decide) factor (by decide) (ratio width) is
  rw [count] at e
  exact normalize1024 e

theorem vsSecond :
    2^501 * dist (prefixes mat ys is) (real h is) (real g is) ≤ denom mat ys draws is :=
  normalizePair (via _ _ _ (ideal draws is))
    (vsUniform h is count width) (vsUniform g is count width)

variable {zs : List Z} {q : Int}
variable (k : Kernel (A × List Y) zs q) (qq : 0 ≤ q)
include qq

theorem withOutputs :
    2^502 * dist (cross (prefixes mat ys is) zs Prod.mk)
      (joint k (real h is)) (joint k (ideal draws is)) ≤ denom mat ys draws is * q := by
  rw [jointDist,←Int.mul_assoc]
  exact Int.mul_le_mul_of_nonneg_right (vsUniform h is count width) qq

theorem compareOutputs :
    2^501 * dist (cross (prefixes mat ys is) zs Prod.mk)
      (joint k (real h is)) (joint k (real g is)) ≤ denom mat ys draws is * q := by
  rw [jointDist,←Int.mul_assoc]
  exact Int.mul_le_mul_of_nonneg_right (vsSecond h g is count width) qq

#print axioms permSum
#print axioms reindex
#print axioms translated
#print axioms via
#print axioms fieldSpace
#print axioms ratio
#print axioms normalize1024
#print axioms normalizePair
#print axioms vsUniform
#print axioms vsSecond
#print axioms withOutputs
#print axioms compareOutputs
end Counting
