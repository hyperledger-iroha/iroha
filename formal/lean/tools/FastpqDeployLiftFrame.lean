import FastpqDeployOpeningTrace

/-! The coefficient and slope share a page with the root constants.
Carry both from the initial memory, across the two prologues and the
two nested root calls, into the arithmetic starting at strict word 187. -/
namespace Fastpq.Security.DeployLiftFrame
open WideStack (Stack get put)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open DeployOpeningImage (Layout)
open DeployValidatorInputs (address regs)
open DeployRootPair (Outer)
open DeployWords (coefficientEntry slopeEntry strictEntry negativeEntry correctionEntry)
set_option maxHeartbeats 250000
set_option maxRecDepth 16384

def literals (m : Stack) (slide : Nat) :=
  put (put m (slide+slopeEntry) DeployWords.slope)
    (slide+coefficientEntry) DeployWords.coefficient

def install (m : Stack) (sp slide : Nat) (key : Bytes) :=
  DeployOpeningImage.install (literals m slide) sp slide key

structure Image (slide : Nat) (m : Stack) : Prop where
  coeff : get m (slide+coefficientEntry) 40 = DeployWords.coefficient
  slope : get m (slide+slopeEntry) 40 = DeployWords.slope

structure Loaded (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop where
  input : DeployOpeningImage.Loaded key m sp slide r
  img : Image slide m

theorem order : negativeEntry ≤ slopeEntry ∧ slopeEntry+40 ≤ coefficientEntry ∧
    coefficientEntry+40 ≤ correctionEntry := by decide

theorem loaded (m : Stack) (sp slide : Nat) (r : Bank) (key : Bytes) (w : key.length = 32) :
    Loaded key (install m sp slide key) sp slide (regs r sp) := by
  refine ⟨DeployOpeningImage.loaded _ _ _ _ _ w,?_,?_⟩
  all_goals
    have early : address sp+32 ≤ slide+negativeEntry := by
      unfold address negativeEntry
      split <;> omega
    have a : DeployWords.unit.length = 40 := rfl
    have b : DeployWords.negative.length = 32 := rfl
    have c : DeployWords.correction.length = 40 := rfl
    have d : DeployWords.difference.length = 40 := rfl
    have e : DeployWords.one.length = 16 := rfl
    have f : DeployWords.curve.length = 40 := rfl
    have g : DeployWords.zero.length = 40 := rfl
    have h : DeployWords.coefficient.length = 40 := rfl
    have span : DeployWords.oneEntry+16 ≤ negativeEntry ∧
        negativeEntry+32 ≤ DeployWords.zeroEntry ∧ DeployWords.zeroEntry+40 ≤ slopeEntry ∧
        slopeEntry+40 ≤ DeployWords.unitEntry ∧ DeployWords.unitEntry+40 ≤ DeployWords.curveEntry ∧
        DeployWords.curveEntry+40 ≤ DeployWords.differenceEntry ∧
        DeployWords.differenceEntry+40 ≤ coefficientEntry ∧ coefficientEntry+40 ≤ correctionEntry := by decide
    unfold install DeployOpeningImage.install DeployRootImage.install
      DeployValidatorInputs.install DeployRootSegment.install DeployOpeningImage.literals literals
    simp (disch := omega) only [AffineFrame.apart]
    exact AffineFrame.read _ _ _ _ rfl

variable {m n : Stack} {sp slide : Nat} {s t : CPU} {i j : Nat}

theorem bounds (l : Layout sp slide) :
    slide+coefficientEntry+40 ≤ 2^64 ∧ slide+slopeEntry+40 ≤ 2^64 ∧
    (slide+coefficientEntry+40 ≤ sp-736 ∨ sp+816 ≤ slide+coefficientEntry) ∧
    (slide+slopeEntry+40 ≤ sp-736 ∨ sp+816 ≤ slide+slopeEntry) := by
  have := l.safe
  have := l.apart
  have := order
  omega

theorem Image.move (img : Image slide m) (l : Layout sp slide)
    (eq : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → n i = m i) : Image slide n := by
  have := order
  have := l.apart
  refine ⟨Eq.trans ?_ img.coeff,Eq.trans ?_ img.slope⟩
  all_goals
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact eq _ (by omega)

theorem Image.entered {r : Bank} (img : Image slide m) (l : Layout sp slide)
    (eq : Outer sp (DeployValidatorFrames.frame m sp slide r) s) : Image slide s.mem :=
  img.move l fun i hi => (eq i (by omega)).trans
    (DeployValidatorFrames.untouched m sp slide r i (by omega))

structure At (sp slide : Nat) (s : CPU) (i : Nat) : Prop where
  stk : s.sp = sp
  pc : s.pc = slide+strictEntry+4*i
  base : s.reg 20 = (sp+288).toUInt64
  bias : s.reg 21 = GuardCarry.base.toUInt64
  fp : s.reg 29 = (sp+800).toUInt64
  img : Image slide s.mem

theorem At.next (p : At sp slide s i) (l : Layout sp slide) (stk : t.sp = s.sp)
    (pc : t.pc = slide+strictEntry+4*j) (a : t.reg 20 = s.reg 20) (b : t.reg 21 = s.reg 21)
    (f : t.reg 29 = s.reg 29) (eq : Outer sp s t) : At sp slide t j :=
  ⟨stk.trans p.stk,pc,a.trans p.base,b.trans p.bias,f.trans p.fp,
    p.img.move l fun i hi => eq i (by omega)⟩

theorem At.advance (p : At sp slide s i) (l : Layout sp slide) (stk : t.sp = s.sp)
    (pc : t.pc = slide+strictEntry+4*j) (k : GuardPowerSteps.Kept s.reg t.reg)
    (eq : Outer sp s t) : At sp slide t j :=
  p.next l stk pc (k 20 (by decide) (by decide)) (k 21 (by decide) (by decide))
    (k 29 (by decide) (by decide)) eq

#print axioms loaded
#print axioms bounds
#print axioms Image.entered
#print axioms At.advance
end Fastpq.Security.DeployLiftFrame
