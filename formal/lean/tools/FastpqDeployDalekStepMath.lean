import FastpqGuardRound
import FastpqGuardDalek
import FastpqDeployGuardWords

/-! Dalek extracts the coordinate into five 51-bit limbs. Its square
stops after carrying from limb zero back into limb one. Its subtraction
adds 16p−1 and carries all five limbs in parallel. The two results
have the intended field values without requiring a unique limb form. -/
namespace Fastpq.Security.DeployDalekStep
open StrictField (Limbs B eval value Tight Bound)
open NoritoProof (Bytes)
open GuardDalek (limb)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

def y (key : Bytes) : Limbs :=
  ⟨limb key 0 0,limb key 6 3,limb key 12 6,limb key 19 1,limb key 24 12⟩

theorem y_eq (key : Bytes) : eval (y key) = GuardDalek.coordinate key := rfl

theorem unpacked (key : Bytes) (w : key.length = 32) :
    eval (y key) = SignatureInput.yPart key := (y_eq key).trans (GuardDalek.unpacked key w)

theorem tight (key : Bytes) : Tight (y key) := by
  have lt (k s : Nat) : limb key k s ≤ B := Nat.le_of_lt (Nat.mod_lt _ (by decide : 0 < 2^51))
  exact ⟨lt 0 0,lt 6 3,lt 12 6,lt 19 1,lt 24 12⟩

def short (p : Limbs) : Limbs :=
  ⟨StrictField.wrap p%B,StrictField.tail p,p.c%B,p.d%B,p.e%B⟩

def square (x : Limbs) := short (StrictField.chain (StrictField.squares x))

theorem square_eval (x : Limbs) : eval (square x) = eval (StrictField.sq x) := by
  unfold square short StrictField.sq StrictField.carry
  simp only [eval,B]
  omega

theorem square_bound {x : Limbs} (h : Tight x) : Bound (2*B-1) (square x) := by
  have safe := StrictField.product_bounds (StrictField.relax h) (StrictField.relax h)
  rw [← StrictField.squares_exact] at safe
  have r := (StrictField.carry_wide safe).2.2.2.2.2.1
  simp only [square,short,Bound,B] at *
  omega

theorem square_value {x : Limbs} (h : Tight x) :
    value (square x) = SignatureInput.square (value x) := by
  rw [value,square_eval]
  exact (StrictField.sq_eq (StrictField.relax h)).2

def bias : Limbs := ⟨16*B-305,16*B-16,16*B-16,16*B-16,16*B-16⟩

def parallel (p : Limbs) : Limbs :=
  ⟨p.e/B*19+p.a%B,p.b%B+p.a/B,p.c%B+p.b/B,p.d%B+p.c/B,p.e%B+p.d/B⟩

def numerator (x : Limbs) := parallel (StrictField.add x bias)

theorem biased (x : Limbs) :
    eval (StrictField.add x bias) + 1 = eval x + 16*SignatureInput.prime := by
  simp only [eval,StrictField.add,bias,B,SignatureInput.prime]
  omega

theorem parallel_eval (p : Limbs) :
    eval (parallel p) + p.e/B*SignatureInput.prime = eval p := by
  simp only [eval,parallel,B,SignatureInput.prime]
  omega

theorem numerator_value (x : Limbs) :
    value (numerator x) = SignatureInput.sub (value x) 1 := by
  have a := biased x
  have b := parallel_eval (StrictField.add x bias)
  unfold numerator value SignatureInput.sub
  unfold SignatureInput.prime at *
  omega

theorem bias_bound {x : Limbs} (h : Bound (2*B-1) x) :
    Bound (18*B-1) (StrictField.add x bias) := by
  simp only [Bound,StrictField.add,bias,B] at *
  omega

theorem numerator_bound {x : Limbs} (h : Bound (2*B-1) x) :
    Bound (B+322) (numerator x) := by
  have safe := bias_bound h
  simp only [Bound,numerator,parallel,B] at *
  omega

theorem values (key : Bytes) (w : key.length = 32) :
    let p := y key
    let q := square p
    let a := SignatureInput.yPart key % SignatureInput.prime
    value q = SignatureInput.square a ∧
    value (numerator q) = SignatureInput.sub (SignatureInput.square a) 1 := by
  have v : value (y key) = SignatureInput.yPart key % SignatureInput.prime := by
    rw [value,unpacked key w]
  simp only [numerator_value,square_value (tight key),v,and_self]

#print axioms y_eq
#print axioms unpacked
#print axioms square_bound
#print axioms numerator_bound
#print axioms values
end Fastpq.Security.DeployDalekStep
