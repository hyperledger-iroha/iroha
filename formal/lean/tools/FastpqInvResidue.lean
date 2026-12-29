import FastpqInvSetup
import FastpqInvCombine
import FastpqInvTermination
import FastpqInvFold

/-! The second column of the accumulated matrix tracks the two modular
coefficients. The initial seed accounts for all 590 divisions by two.
The sign adjustment in the last block selects the unit multiple of Z. -/
namespace Fastpq.Security.InvResidue
open InvSteps InvMatrix
open InvSetup (seed scale)
open SignatureInput (prime invert mul)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192
set_option exponentiation.threshold 1024

def p : Int := prime
def Ready (x : Int) := 0 ≤ x ∧ x < 2^256
def Weight (x : Int) (r : InvMatrix.Row) := Ready x ∧ x%p = (r.b * seed)%p
def Trace (t : Mat) (u v : Int) := Weight u t.x ∧ Weight v t.y

theorem start : Trace one 0 seed := by
  have h := InvSetup.literals.2.2.2.1
  have room : seed < 2^256 := Nat.lt_trans h (by decide : prime < 2^256)
  simp only [Trace,Weight,one,Int.zero_mul,Int.one_mul,Ready,and_true,Int.zero_emod]
  omega

theorem range (r : InvMatrix.Row) (x y : Int) (budget : r.a.natAbs+r.b.natAbs ≤ 2^59)
    (hx : Ready x) (hy : Ready y) : -2^315 < dot r x y ∧ dot r x y < 2^315 := by
  have bound : (dot r x y).natAbs ≤ 2^59*(2^256-1) := by
    have h := Nat.mul_le_mul_right (2^256-1) budget
    rw [Nat.add_mul] at h
    unfold dot
    apply Nat.le_trans (Int.natAbs_add_le ..)
    rw [Int.natAbs_mul,Int.natAbs_mul]
    unfold Ready at hx hy
    exact Nat.le_trans (Nat.add_le_add (Nat.mul_le_mul_left _ (by omega))
      (Nat.mul_le_mul_left _ (by omega))) h
  omega

theorem weights {m : Mat} {u v : Int} (h : Trace m u v) (r : InvMatrix.Row) :
    dot r u v % p = ((times r m).b*seed)%p := by
  have x := h.1.2
  have y := h.2.2
  simp only [dot,times]
  rw [Int.add_emod,Int.mul_emod r.a u,Int.mul_emod r.b v,x,y,
    ← Int.mul_emod,← Int.mul_emod,Int.add_mul,Int.mul_assoc,Int.mul_assoc r.b,← Int.add_emod]

theorem updated {m : Mat} {u v : Int} (h : Trace m u v)
    (r : InvMatrix.Row) (b : r.a.natAbs+r.b.natAbs ≤ 2^59) :
    Weight (InvFold.loose (dot r u v)) (times r m) := by
  obtain ⟨lo,hi,eq⟩ := InvFold.reduced _ (range r u v b h.1.1 h.2.1)
  exact ⟨⟨lo,hi⟩,eq.trans (weights h r)⟩

theorem noInput (s : State) (e : s.g = 0) (n : Nat) :
    (run s n).g = 0 ∧ (matrix s n).x.b = 0 := by
  induction n with
  | zero => exact ⟨e,rfl⟩
  | succ n ih =>
    have k : pick (run s n) = .even := by simp [pick,ih.1]
    rw [run,step,matrix,k]
    simp [move,update,twice,ih]

theorem unseed (x a b : Int) (h : a*p + b*x = 2^590) :
    x*(b*seed)%p = 1 := by
  have e : x*(b*seed) = (seed:Int)*2^590 + p*(-(seed:Int)*a) := by
    have f : b*x = 2^590 - a*p := by omega
    rw [show x*(b*seed) = (seed:Int)*(b*x) by grind,f]
    grind
  rw [e,Int.add_mul_emod_self_left]
  have a := congrArg (fun k : Nat => (k : Int)) scale
  simp only [Int.natCast_emod,Int.natCast_mul,Int.natCast_pow,Int.cast_ofNat_Int] at a
  exact a

theorem finish (z : Nat) (r : InvMatrix.Row)
    (h : dot r (initial z).f (initial z).g = 2^590) (nz : z%prime ≠ 0) :
    (r.b*seed)%p = (invert z : Int) := by
  have value := unseed (initial z).g r.a r.b h
  let w := (r.b*seed)%p
  have lo : 0 ≤ w := Int.emod_nonneg _ (by decide : p ≠ 0)
  have hi : w < prime := Int.emod_lt_of_pos _ (by decide : 0 < p)
  have right : (w.toNat:Int) = w := Int.toNat_of_nonneg lo
  have good : mul z w.toNat = 1 := by
    unfold mul
    rw [← Nat.mod_mul_mod z w.toNat]
    apply Int.ofNat_inj.mp
    rw [Int.natCast_emod,Int.natCast_mul,right]
    change (initial z).g * ((r.b*seed)%p) % p = 1
    rw [Int.mul_emod,Int.emod_emod,← Int.mul_emod,value]
  have ok := GroupInverse.unique _ _ nz good
  rw [Nat.mod_eq_of_lt (by omega : w.toNat < prime)] at ok
  exact right.symm.trans (congrArg Int.ofNat ok)

end Fastpq.Security.InvResidue
