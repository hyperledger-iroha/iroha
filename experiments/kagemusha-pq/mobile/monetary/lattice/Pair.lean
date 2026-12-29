import Columns

/-!
Two adaptive coefficient commitments under the same public matrix.
The second deterministic payload may depend on the first commitment.
Blind tapes remain independent and are never exposed in this model.
-/
namespace DirectCounts
open Lean.Grind

variable {H R Y : Type}

theorem positive (l : List H) (f : H → Int) (h : ∀ i, 0 ≤ f i) :
    0 ≤ S f l := by
  have a := mono l (fun _ => 0) f (fun i _ => h i)
  rw [const,Int.mul_zero] at a
  exact a

theorem nonneg (rs : List R) (g : H → R → Y) (h : H) (y : Y) :
    0 ≤ f rs g h y := by
  apply positive
  intro i
  unfold eq
  split <;> decide

theorem triangle (m k x y : Int) (hm : 0 ≤ m) (hk : 0 ≤ k) (hy : 0 ≤ y) :
    gap (m*m) (k*k) (x*y) ≤ (m*gap m k x)*y + k*gap m k y := by
  have h1 : m*x-k ≤ gap m k x ∧ k-m*x ≤ gap m k x := by
    unfold gap; split <;> omega
  have h2 : m*y-k ≤ gap m k y ∧ k-m*y ≤ gap m k y := by
    unfold gap; split <;> omega
  have a := Int.mul_le_mul_of_nonneg_left h1.1 (Int.mul_nonneg hm hy)
  have b := Int.mul_le_mul_of_nonneg_left h1.2 (Int.mul_nonneg hm hy)
  have c := Int.mul_le_mul_of_nonneg_left h2.1 hk
  have d := Int.mul_le_mul_of_nonneg_left h2.2 hk
  have h3 : m*m*(x*y)-k*k = m*y*(m*x-k)+k*(m*y-k) := by grind
  have h4 : k*k-m*m*(x*y) = m*y*(k-m*x)+k*(k-m*y) := by grind
  have h5 : m*gap m k x*y = m*y*gap m k x := by grind
  unfold gap at *
  split <;> omega

variable (hs : List H) (rs : List R) (ys : List Y)
  (a : H → R → Y) (b : Y → H → R → Y)

noncomputable def joint :=
  S (fun h => S (fun y => S (fun z =>
    gap (ys.length*ys.length : Int) (rs.length*rs.length : Int)
      (f rs a h y * f rs (b y) h z)) ys) ys) hs

theorem chain (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) :
    joint hs rs ys a b ≤
      (ys.length : Int)*rs.length*dist hs rs ys a +
        (rs.length : Int)*S (fun y => dist hs rs ys (b y)) ys := by
  let m : Int := ys.length
  let k : Int := rs.length
  let k1 h y := gap m k (f rs a h y)
  let k2 h y := S (fun z => gap m k (f rs (b y) h z)) ys
  have slot (h : H) (y : Y) (_ : y ∈ ys) :
      S (fun z => gap (m*m) (k*k) (f rs a h y * f rs (b y) h z)) ys ≤
        m*k*k1 h y + k*k2 h y := by
    have u := mono ys _ _ (fun z _ => triangle m k (f rs a h y) (f rs (b y) h z)
      (by unfold m; omega) (by unfold k; omega) (nonneg rs (b y) h z))
    rw [add,scale,scale,total rs ys (b y) dy complete] at u
    unfold k1 k2
    have e : m * gap m k (f rs a h y) * k = m * k * gap m k (f rs a h y) := by grind
    rw [e] at u
    exact u
  have row (h : H) (_ : h ∈ hs) :
      S (fun y => S (fun z => gap (m*m) (k*k) (f rs a h y * f rs (b y) h z)) ys) ys ≤
      m*k*S (k1 h) ys + k*S (k2 h) ys := by
    have r := mono ys _ _ (slot h)
    rw [add,scale,scale] at r
    exact r
  have z := mono hs _ _ row
  rw [add,scale,scale,swap hs ys k2] at z
  exact z

theorem adaptive (dr : rs.Nodup) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys)
    (u : Universal hs rs ys a) (v : ∀ y, Universal hs rs ys (b y))
    (width : (ys.length : Int) = 18446744069414584321^64)
    (bits : (rs.length : Int) = 2^5120) :
    2^512 * joint hs rs ys a b ≤ 2*(hs.length : Int)*ys.length*ys.length*rs.length*rs.length := by
  have h1 := direct hs rs ys a dr dy complete u width bits
  have h2 := mono ys _ _ (fun y _ => direct hs rs ys (b y) dr dy complete (v y) width bits)
  rw [scale,const] at h2
  have h := chain hs rs ys a b dy complete
  have h3 := Int.mul_le_mul_of_nonneg_left h (show (0 : Int) ≤ 2^512 by decide +kernel)
  rw [Int.mul_add,Int.mul_left_comm (2^512 : Int),Int.mul_left_comm (2^512 : Int)] at h3
  have c := Int.mul_le_mul_of_nonneg_left h1
    (Int.mul_nonneg (show (0:Int) ≤ ys.length by omega) (show (0:Int) ≤ rs.length by omega))
  have d := Int.mul_le_mul_of_nonneg_left h2 (show (0:Int) ≤ rs.length by omega)
  apply Int.le_trans h3
  apply Int.le_trans (Int.add_le_add c d)
  apply Int.le_of_eq
  grind

#print axioms triangle
#print axioms chain
#print axioms adaptive
end DirectCounts
