import FastpqDeployDalekAgreement

/-! Enter the validator in an existing memory. The image can lie on
either side of its stack, and X0 can point anywhere outside the stack
workspace, including into a read-only part of the image. The argument
and the whole mapped image survive the return. -/
namespace Fastpq.Security.DeployMapped
open GuardSave (Bank)
open DeployDalekCaller (Volatile)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open NoritoProof (Bytes)
open WideStack (Stack get)
open DeployWords (weightsEntry oneEntry negativeEntry slopeEntry unitEntry curveEntry
  zeroEntry differenceEntry coefficientEntry correctionEntry)

/-- Literal observations at the virtual addresses of the strict path
and the validator's zero test. -/
structure Constants (slide : Nat) (m : Stack) : Prop where
  weights : get m (slide+weightsEntry) 16 = DeployWords.weights
  one : get m (slide+oneEntry) 16 = DeployWords.one
  negative : get m (slide+negativeEntry) 32 = DeployWords.negative
  slope : get m (slide+slopeEntry) 40 = DeployWords.slope
  unit : get m (slide+unitEntry) 40 = DeployWords.unit
  curve : get m (slide+curveEntry) 40 = DeployWords.curve
  zero : get m (slide+zeroEntry) 40 = DeployWords.zero
  difference : get m (slide+differenceEntry) 40 = DeployWords.difference
  coefficient : get m (slide+coefficientEntry) 40 = DeployWords.coefficient
  correction : get m (slide+correctionEntry) 40 = DeployWords.correction

/-- The incoming SP is sp + 1216. The validator uses a 400-byte frame
and permits 2176 more bytes below it, down to sp - 1360. The last
segment ends at the exclusive upper limit of the image. -/
structure Placement (sp slide : Nat) : Prop where
  page : slide%16384 = 0
  fits : slide+0x118d08000 ≤ 2^64
  low : 1360 ≤ sp
  high : sp+1216 < 2^64
  aligned : sp%16 = 0
  apart : slide+0x118d08000 ≤ sp-1360 ∨ sp+1216 ≤ slide+0x100000000

/-- X0 addresses the 32 input bytes without wrapping into the workspace. -/
structure Argument (key : Bytes) (m : Stack) (sp : Nat) (r : Bank) : Prop where
  fits : (r 0).toNat+32 ≤ 2^64
  apart : (r 0).toNat+32 ≤ sp-1360 ∨ sp+1216 ≤ (r 0).toNat
  value : get m (r 0).toNat 32 = key

variable {sp slide : Nat} {key : Bytes} {m : Stack} {r : Bank}

theorem Placement.layout (p : Placement sp slide) : Layout sp slide := by
  have h := p.apart
  have f := p.fits
  have l := p.low
  have pg : slide%4096 = 0 :=
    (Nat.mod_mod_of_dvd slide (show 4096 ∣ 16384 by decide)).symm.trans (by rw [p.page])
  refine ⟨⟨⟨⟨by omega,p.high,p.aligned,pg,?_,?_⟩,?_,?_⟩,?_⟩,by omega,?_,?_,?_⟩
  all_goals
    simp only [unitEntry,correctionEntry,negativeEntry,oneEntry,weightsEntry]
    omega

theorem Argument.width (a : Argument key m sp r) : key.length = 32 := by
  rw [← a.value,WideStack.get,List.length_map,List.length_range]

theorem loaded (c : Constants slide m) (a : Argument key m sp r) :
    Loaded key m sp slide r := by
  have gap (ptr : Nat) (h : ptr+32 ≤ sp-1360 ∨ sp+1216 ≤ ptr) :
      (ptr+32 ≤ sp-736 ∨ sp+1216 ≤ ptr) ∧
      (ptr+32 ≤ sp+816-2176 ∨ sp+1216 ≤ ptr) := by clear c a; omega
  obtain ⟨early,late⟩ := gap _ a.apart
  exact ⟨⟨⟨⟨a.fits,early,a.value⟩,c.unit,
    ⟨⟨⟨c.correction,c.negative⟩,c.difference⟩,c.one,c.zero,c.curve⟩⟩,
    ⟨c.coefficient,c.slope⟩⟩,late,c.weights⟩

theorem validator (v z : Volatile) (p : Placement sp slide) (c : Constants slide m)
    (a : Argument key m sp r) :
    ∃ t, DeployDalekCaller.run v z m sp slide r = some t ∧
      Returned m sp r t (DeployDalekTotal.status key) ∧ Argument key t.mem sp r ∧
      ∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → t.mem i = m i := by
  obtain ⟨t,run,ret,arg,_⟩ := DeployDalekCaller.validator v z p.layout a.width (loaded c a)
  refine ⟨t,run,ret,⟨a.fits,a.apart,arg⟩,fun i lo hi => ret.outside i ?_⟩
  have := p.apart
  omega

#print axioms Placement.layout
#print axioms Argument.width
#print axioms loaded
#print axioms validator
end Fastpq.Security.DeployMapped
