import FastpqDeployGroupField
import FastpqDeployReturnOutput

/-! Refine the two mapped coordinate writes to four ordered STPs.
The comparison is extensional on the complete process, including source
offsets and permissions. The register tuples here are inputs to the
stores. Their production by the group arithmetic is a separate step. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (sp get)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access patch_allow)
open ReturnPoint (limbs words)
open ScalarWords (value)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

/-- V2472–2473 use X22 = SP+512. V2575–2576 use X22 = SP+544. -/
def storePairs (a : Caller) (m : Process) (x y : Nat) : Option Process := do
  let t ← storeRegs m (sp a+512) (words x)
  storeRegs t (sp a+544) (words y)

private theorem wordValue {x : Nat} (hx : x < 2^256) : value (limbs (words x)) = x := by
  simp only [limbs,words,value,Nat.toUInt64,UInt64.toNat_ofNat']
  omega

theorem storePairs_eq (a : Caller) (m : Process) {x y : Nat}
    (hx : x < 2^256) (hy : y < 2^256) :
    storePairs a m x y = storeXY a m x y := by
  cases left : allow m true (sp a+512) 32 <;> cases right : allow m true (sp a+544) 32 <;>
    simp only [storePairs,storeRegs_eq,wordValue hx,wordValue hy,storeXY,
      guard,left,right,patch_allow,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some] <;> rfl

theorem storedPairs {a : Caller} {m : Process} {x y : Nat}
    (acc : Access a m) (hx : x < 2^256) (hy : y < 2^256) :
    ∃ out, storePairs a m x y = some out ∧ loadXY a out = some (x,y) ∧
      Access a out ∧ allow out = allow m ∧
      ∀ ptr, ptr+32 ≤ sp a+512 ∨ sp a+576 ≤ ptr →
        get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  rw [storePairs_eq a m hx hy]
  exact storedXY acc hx hy

#print axioms storePairs_eq
#print axioms storedPairs
end Fastpq.Security.DeployReturn
