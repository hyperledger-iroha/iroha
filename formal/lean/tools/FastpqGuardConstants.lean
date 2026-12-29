import FastpqGuardText
import FastpqFiatPoint

/-! Five little-endian u64 limbs per field constant. The strict routine
loads the first four limbs of −(a−d) with two LDRs. The fifth comes from
a MOVZ followed by three MOVKs, then STUR at FP−144. -/
namespace Fastpq.Security.GuardConstants
open StrictField (Fp Limbs Tight)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

def read (b : Bytes) : Limbs :=
  let word := fun i => little ((b.drop i).take 8)
  ⟨word 0,word 8,word 16,word 24,word 32⟩

def half (w : Nat) := (w/32)%65536
def finalWord :=
  let code := GuardText.strict
  half code[171]! + 2^16*(half code[172]! + 2^16*(half code[173]! + 2^16*half code[174]!))

def negBytes := GuardText.negative ++ writeLE 8 finalWord

theorem build :
    (GuardText.strict.drop 171).take 5 =
      [0xd296dfe8,0xf2b9dc48,0xf2c406c8,0xf2e000a8,0xf81703a8] ∧
    finalWord = 0x52036cee2b6ff := by decide +kernel

def field (b : Bytes) (h : Tight (read b)) : Fp := ⟨read b,h⟩

def unit : Fp := field GuardText.unit (by unfold Tight StrictField.Bound; decide +kernel)
def zero : Fp := field GuardText.zero (by unfold Tight StrictField.Bound; decide +kernel)
def slope : Fp := field GuardText.slope (by unfold Tight StrictField.Bound; decide +kernel)
def curve : Fp := field GuardText.curve (by unfold Tight StrictField.Bound; decide +kernel)
def coefficient : Fp := field GuardText.coefficient (by unfold Tight StrictField.Bound; decide +kernel)
def difference : Fp := field GuardText.difference (by unfold Tight StrictField.Bound; decide +kernel)
def negative : Fp := field negBytes (by unfold Tight StrictField.Bound; decide +kernel)
def correction : Fp := field GuardText.correction (by unfold Tight StrictField.Bound; decide +kernel)

theorem unit_eq : unit = FiatPoint.one := by rw [FiatPoint.one_eq]; rfl
theorem zero_eq : zero = StrictField.zeroF := by rfl
theorem slope_eq : slope = FiatPoint.constant SignatureInput.slope := by rw [FiatPoint.constant_eq]; rfl
theorem curve_eq : curve = FiatPoint.constant SignatureInput.d := by rw [FiatPoint.constant_eq]; rfl
theorem coeff_eq : coefficient = FiatPoint.constant SignatureInput.coeff := by rw [FiatPoint.constant_eq]; rfl
theorem diff_eq : difference = FiatPoint.constant SignatureInput.aMd := by rw [FiatPoint.constant_eq]; rfl
theorem neg_eq : negative = FiatPoint.neg (FiatPoint.constant SignatureInput.aMd) := by
  rw [FiatPoint.neg_eq,FiatPoint.constant_eq]; rfl
theorem correction_eq : correction = FiatPoint.constant SignatureInput.sqrtM1 := by
  rw [FiatPoint.constant_eq]; rfl

end Fastpq.Security.GuardConstants
