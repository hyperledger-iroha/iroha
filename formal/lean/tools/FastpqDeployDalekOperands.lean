import FastpqDeployDalekDenominator
import FastpqDeployDalekStep
import FastpqDeployDalekSignField

/-! Connect the coordinate read from the signed key to the two inputs
to sqrt_ratio_i. For every possible loose returned root, follow the
high bit of that key through sign selection and the extended T product. -/
namespace Fastpq.Security.DeployDalekOperands
open StrictField (Limbs B Loose value)
open NoritoProof (Bytes)
open DeployDalekStep (y square numerator)
open DeployDalekDenominator (denominator)
open DeployDalekProduct (mul)
open DeployDalekSign (select)
set_option maxRecDepth 24000
set_option maxHeartbeats 950000

def inputs (key : Bytes) : Option (Limbs × Limbs × Limbs) := do
  let (p,q,u) ← DeployDalekStep.run key
  let v ← DeployDalekDenominator.run q
  return (p,u,v)

def outputs (key : Bytes) (x : Limbs) (last : UInt8) : Option (Limbs × Limbs) := do
  let (p,_,_) ← DeployDalekStep.run key
  let a ← DeployDalekSign.run 0 DeployWords.dalekBias last x
  let t ← DeployDalekProduct.run a p
  return (a,t)

def valueY (key : Bytes) := SignatureInput.yPart key % SignatureInput.prime

structure Prepared (key : Bytes) (p u v : Limbs) : Prop where
  coordinates : inputs key = some (p,u,v)
  bounds : Loose p ∧ Loose u ∧ Loose v
  yValue : value p = valueY key
  uValue : value u = SignatureInput.sub (SignatureInput.square (valueY key)) 1
  vValue : value v =
    (SignatureInput.mul (SignatureInput.square (valueY key)) SignatureInput.d + 1)%SignatureInput.prime

theorem ready (key : Bytes) (w : key.length = 32) :
    Prepared key (y key) (numerator (square (y key))) (denominator (square (y key))) := by
  have sq := DeployDalekStep.square_bound (DeployDalekStep.tight key)
  have num := DeployDalekStep.numerator_bound sq
  have bounds : Loose (square (y key)) ∧ Loose (numerator (square (y key))) := by
    simp only [Loose,StrictField.Bound,B] at sq num ⊢
    omega
  have vals := DeployDalekStep.values key w
  refine ⟨?_,⟨StrictField.relax (DeployDalekStep.tight key),bounds.2,
    DeployDalekDenominator.loose _⟩,?_,vals.2,?_⟩
  · simp only [inputs,DeployDalekStep.executed key w,Option.bind_eq_bind,Option.bind_some,
      DeployDalekDenominator.executed]
    rfl
  · rw [value,DeployDalekStep.unpacked key w,valueY]
  · rw [DeployDalekDenominator.projected bounds.1,vals.1]
    rfl

def chosen (key : Bytes) (x : Limbs) :=
  if SignatureInput.signBit key = 0 then value x else SignatureInput.neg (value x)

theorem sign (key : Bytes) (w : key.length = 32) :
    ∃ last, key.drop 31 = [last] ∧ (last.toNat < 128 ↔ SignatureInput.signBit key = 0) := by
  obtain ⟨last,k,h⟩ := GuardDalek.signBit (fun _ => 0) 0 key w
  rw [GuardDalek.sign,UInt32.toNat_shiftRight,UInt8.toNat_toUInt32,Nat.shiftRight_eq_div_pow] at h
  change last.toNat / 128 = SignatureInput.signBit key at h
  refine ⟨last,k,?_⟩
  omega

theorem coordinates (key : Bytes) (w : key.length = 32) :
    ∃ last, key.drop 31 = [last] ∧ ∀ x : Limbs, Loose x →
      ∃ a t, outputs key x last = some (a,t) ∧ Loose a ∧ Loose t ∧
        value a = chosen key x ∧ value t = SignatureInput.mul (chosen key x) (valueY key) := by
  obtain ⟨last,k,h⟩ := sign key w
  refine ⟨last,k,?_⟩
  intro x hx
  have loose := DeployDalekSign.sign_loose last hx
  have res := ready key w
  have product := DeployDalekProduct.projected loose res.bounds.1
  have va : value (select last x) = chosen key x := by
    simp only [DeployDalekSign.sign_value _ (DeployDalekSign.fitsLoose hx),chosen,h]
  refine ⟨select last x,mul (select last x) (y key),?_,loose,product.1,va,?_⟩
  · simp only [outputs,DeployDalekStep.executed key w,Option.bind_eq_bind,Option.bind_some,
      DeployDalekSign.executed 0 rfl,DeployDalekProduct.executed]
    rfl
  · rw [product.2,res.yValue,va]

#print axioms ready
#print axioms sign
#print axioms coordinates
end Fastpq.Security.DeployDalekOperands
