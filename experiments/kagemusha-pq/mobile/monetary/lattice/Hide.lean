import Counts

/-!
Bounds the statistical distance from uniform of the joint setup and
commitment distribution under a 2-universal family. The setup may be
known before the private payload is chosen. No claim is made about the
terminal opening, implementation, or a concrete matrix.
-/
namespace DirectCounts
open scoped Classical

def gap (m k z : Int) : Int := if m*z < k then k-m*z else m*z-k

theorem tangent (m k z t : Int) :
    2*t*gap m k z ≤ m*m*(z*z) + ((-2*m*k)*z + (k*k+t*t)) := by
  unfold gap
  split
  · have := Int.sq_nonneg (k-m*z-t)
    grind
  · have := Int.sq_nonneg (m*z-k-t)
    grind

theorem bank (b m k t v l : Int)
    (pb : 0 ≤ b) (pm : 0 ≤ m) (pt : 0 < t)
    (hs : m*k ≤ t*t)
    (hv : m*v ≤ k*(b*m+k*b))
    (hl : 2*t*l ≤ m*m*v+b*((-2*m*k)*k+m*(k*k+t*t))) :
    l ≤ b*m*t := by
  have h1 := Int.mul_le_mul_of_nonneg_left hv pm
  have h2 := Int.mul_le_mul_of_nonneg_left hs (Int.mul_nonneg pb pm)
  apply Int.le_of_mul_le_mul_left (a := 2*t) _ (Int.mul_pos (by decide) pt)
  calc
    2*t*l ≤ m*m*v+b*((-2*m*k)*k+m*(k*k+t*t)) := hl
    _ = m*(m*v)+b*((-2*m*k)*k+m*(k*k+t*t)) := by grind
    _ ≤ m*(k*(b*m+k*b))+b*((-2*m*k)*k+m*(k*k+t*t)) := Int.add_le_add_right h1 _
    _ = b*m*(m*k)+b*m*(t*t) := by grind
    _ ≤ b*m*(t*t)+b*m*(t*t) := Int.add_le_add_right h2 _
    _ = 2*t*(b*m*t) := by grind

variable {H R Y : Type}
variable (hs : List H) (rs : List R) (ys : List Y) (g : H → R → Y)

noncomputable def dist :=
  S (fun h => S (fun y => gap ys.length rs.length (f rs g h y)) ys) hs

theorem l1 (dr : rs.Nodup) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys)
    (u : Universal hs rs ys g) (t : Int) (pt : 0 < t)
    (ts : (ys.length : Int)*rs.length ≤ t*t) :
    dist hs rs ys g ≤ (hs.length : Int)*ys.length*t := by
  let m : Int := ys.length
  let k : Int := rs.length
  have atRow (h : H) (_ : h ∈ hs) :
      2*t*S (fun y => gap m k (f rs g h y)) ys ≤
      m*m*S (fun y => f rs g h y * f rs g h y) ys +
      ((-2*m*k)*k + m*(k*k+t*t)) := by
    have a := mono ys _ _ (fun y _ => tangent m k (f rs g h y) t)
    rw [scale,add,scale,add,scale,const,total rs ys g dy complete] at a
    exact a
  have b := mono hs _ _ atRow
  rw [scale,add,scale,const] at b
  exact bank hs.length m k t _ _ (by omega) (by unfold m; omega)
    pt ts (secondBound hs rs ys g dr dy complete u) b

/-- The raw integer l1 distance has denominator |H|·|Y|·|R|.
Total variation uses twice that denominator. -/
theorem direct (dr : rs.Nodup) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys)
    (u : Universal hs rs ys g) (width : (ys.length : Int) = 18446744069414584321^64)
    (bits : (rs.length : Int) = 2^5120) :
    2^512 * dist hs rs ys g ≤ (hs.length : Int)*ys.length*rs.length := by
  have h := l1 hs rs ys g dr dy complete u (2^4608) (by decide +kernel)
    (by rw [width,bits]; decide +kernel)
  have p := Int.mul_le_mul_of_nonneg_left h (show (0:Int) ≤ 2^512 by decide +kernel)
  rw [Int.mul_left_comm,show (2^512 : Int)*2^4608 = 2^5120 by decide +kernel,←bits] at p
  exact p
#print axioms tangent
#print axioms bank
#print axioms l1
#print axioms direct
end DirectCounts
