import FastpqGroupCertificate

/-! Functional specification of the verifier's inversion chain. The inputs
may be arbitrary natural representatives. A zero residue maps to zero and
every other input returns the unique canonical multiplicative inverse. -/
namespace Fastpq.Security.GroupInverse
open SignatureInput (prime mul invert invert_eq)
open GroupCertificate (modulus)

theorem fermat (x : Nat) (hx : x%prime ≠ 0) : x^(prime-1)%prime = 1 :=
  GroupFermat.fermat prime modulus x hx

theorem canonical (x : Nat) : invert x < prime := by
  rw [invert_eq]
  exact Nat.mod_lt _ (by decide)

theorem zero (x : Nat) (hx : x%prime = 0) : invert x = 0 := by
  rw [invert_eq,Nat.pow_mod,hx,Nat.zero_pow (by decide),Nat.zero_mod]

theorem inverse (x : Nat) (hx : x%prime ≠ 0) : mul x (invert x) = 1 := by
  rw [mul,invert_eq,Nat.mul_mod_mod,Nat.mul_comm,← Nat.pow_succ]
  exact fermat x hx

theorem unique (x y : Nat) (hx : x%prime ≠ 0) (hy : mul x y = 1) :
    y%prime = invert x := by
  have eq := GroupFermat.cancel (GroupFermat.coprime modulus hx) (hy.trans (inverse x hx).symm)
  rwa [Nat.mod_eq_of_lt (canonical x)] at eq

/-- Cancel the common projective scale of a coordinate. -/
theorem unscale (u z : Nat) (hz : z%prime ≠ 0) :
    mul (mul u z) (invert z) = u%prime := by
  have eq := inverse z hz
  unfold mul at eq ⊢
  rw [Nat.mod_mul_mod,Nat.mul_assoc,← Nat.mul_mod_mod,eq,Nat.mul_one]

def Checked : Prop :=
  GroupPrime.Prime prime ∧
  ∀ x, invert x < prime ∧ (x%prime = 0 → invert x = 0) ∧
    (x%prime ≠ 0 → mul x (invert x) = 1 ∧
      (∀ y, mul x y = 1 → y%prime = invert x) ∧
      (∀ u, mul (mul u x) (invert x) = u%prime))

theorem checked : Checked :=
  ⟨modulus,fun x => ⟨canonical x,zero x,fun h =>
    ⟨inverse x h,fun y => unique x y h,fun u => unscale u x h⟩⟩⟩

end Fastpq.Security.GroupInverse
