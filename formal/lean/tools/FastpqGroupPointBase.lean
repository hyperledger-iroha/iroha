import FastpqGroupProduct
import FastpqGroupReduce
import FastpqGroupLinear

/-! Extended coordinates in Graviola's four local point routines.
The 32-byte fields X, Y, Z and W are contiguous. W is the extended
coordinate called T in the signature equation. -/
namespace Fastpq.Security.GroupPointBase
open GroupScan (Field unpack)
open GroupWords (Fits)
open SignatureInput (Point prime mul)

structure Extended where
  x : Field
  y : Field
  z : Field
  w : Field

def val (a : Field) := unpack a % prime

def view (p : Extended) : Point := ⟨val p.x,val p.y,val p.z,val p.w⟩

def Tight (a : Field) := Fits a ∧ unpack a < 2*prime

def Bounded (p : Extended) := Tight p.x ∧ Tight p.y ∧ Tight p.z ∧ Tight p.w

/-- A table lookup can negate X and W. Negating zero can give exactly 2p. -/
def Signed (p : Extended) :=
  (Fits p.x ∧ unpack p.x ≤ 2*prime) ∧ Tight p.y ∧ Tight p.z ∧
    (Fits p.w ∧ unpack p.w ≤ 2*prime)

theorem signed {p : Extended} (h : Bounded p) : Signed p :=
  ⟨⟨h.1.1,Nat.le_of_lt h.1.2⟩,h.2.1,h.2.2.1,
    h.2.2.2.1,Nat.le_of_lt h.2.2.2.2⟩

/-- The mul_4 macro leaves a representative below 2p for any two
four-word inputs, including sums that reached or exceeded 2p. -/
def times (a b : Field) := GroupReduce.reduce false (GroupProduct.product a b)

theorem times_eq (a b : Field) (ha : Fits a) (hb : Fits b) :
    Tight (times a b) ∧ val (times a b) = mul (val a) (val b) := by
  obtain ⟨ok,lt,e⟩ := GroupReduce.weak (GroupProduct.correct a b ha hb)
  exact ⟨⟨ok,lt⟩,e.trans (Nat.mul_mod _ _ _)⟩

end Fastpq.Security.GroupPointBase
