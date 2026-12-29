import FastpqGroupScan
import FastpqWideLimbs

/-! Limb conventions for Graviola's inlined arm64 field operations.
The low pair comes first in memory and the low half comes first in a product. -/
namespace Fastpq.Security.GroupWords
open GroupScan (Field unpack)
open WideLimbs (mul umulh)

def Fits (x : Field) : Prop :=
  x.1.1 < 2^64 ∧ x.1.2 < 2^64 ∧ x.2.1 < 2^64 ∧ x.2.2 < 2^64

def Wide (w : Field × Field) (n : Nat) : Prop :=
  Fits w.1 ∧ Fits w.2 ∧ unpack w.1 + 2^256 * unpack w.2 = n

theorem bound {x : Field} (h : Fits x) : unpack x < 2^256 := by
  unfold Fits at h
  unfold unpack
  omega

theorem halves (x y : Nat) (hx : x < 2^64) (hy : y < 2^64) :
    mul x y < 2^64 ∧ umulh x y < 2^64-1 ∧
      mul x y + 2^64 * umulh x y = x*y := by
  have lim : x*y ≤ (2^64-1)*(2^64-1) := Nat.mul_le_mul (by omega) (by omega)
  unfold mul umulh
  omega

end Fastpq.Security.GroupWords
