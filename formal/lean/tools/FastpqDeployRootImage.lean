import FastpqDeployRootSegment
import FastpqDeployValidatorInputs

/-! Place the public key and the four image constants on one memory.
The actual prologues preserve them. A possible state at 153 exists for
any two field values. Reaching that state from word 8 is a separate step. -/
namespace Fastpq.Security.DeployRootImage
open WideStack (Stack get)
open GuardSave (Bank CPU)
open StrictField (Fp)
open NoritoProof (Bytes)
open DeployRootSegment (Layout Image Start)
open DeployWords (unitEntry negativeEntry differenceEntry correctionEntry)
open DeployValidatorInputs (address regs)
open DeployValidatorFrames (frame enter)
set_option maxRecDepth 16384
set_option maxHeartbeats 170000

def install (m : Stack) (sp slide : Nat) (key : Bytes) :=
  DeployValidatorInputs.install (DeployRootSegment.install m slide) sp slide key

structure Loaded (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop where
  keyAt : DeployValidatorKey.Loaded key m sp r
  unit : DeployPackSites.Mapped slide m
  img : Image slide m

theorem loaded (m : Stack) (sp slide : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :
    Loaded key (install m sp slide key) sp slide (regs r sp) := by
  let s := DeployRootSegment.install m slide
  obtain ⟨lit,arg⟩ := DeployValidatorInputs.loaded s sp slide r key h
  have all := DeployRootSegment.installed m slide
  have small : address sp+32 ≤ slide+negativeEntry := by
    unfold address negativeEntry
    split <;> omega
  have sep : negativeEntry+32 ≤ unitEntry ∧ unitEntry+40 ≤ differenceEntry ∧
      differenceEntry+40 ≤ correctionEntry := by decide
  have unchanged (p n : Nat) (lo : negativeEntry ≤ p) (apart : p+n ≤ unitEntry ∨ unitEntry+40 ≤ p) :
      get (install m sp slide key) (slide+p) n = get s (slide+p) n := by
    unfold install DeployValidatorInputs.install
    have len : DeployWords.unit.length = 40 := rfl
    rw [AffineFrame.apart _ _ _ _ _ (.inr (by omega)),AffineFrame.apart _ _ _ _ _ (by omega)]
  exact ⟨arg,lit,⟨⟨(unchanged correctionEntry 40 (by omega) (by omega)).trans all.correction,
    (unchanged negativeEntry 32 (by omega) (by omega)).trans all.negative⟩,
    (unchanged differenceEntry 40 (by omega) (by omega)).trans all.difference⟩⟩

theorem entered {m r sp slide a} (l : Layout sp slide) (img : Image slide m)
    (run : enter m sp slide r = some a) : Image slide a.mem := by
  rw [DeployValidatorFrames.entered,Option.some.injEq] at run
  subst a
  have untouched (p n : Nat)
      (sep : slide+p+n ≤ sp-736 ∨ sp+1216 ≤ slide+p) :
      get (frame m sp slide r).mem (slide+p) n = get m (slide+p) n := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact DeployValidatorFrames.untouched _ _ _ _ _ (by omega)
  have := l.apart
  have b : negativeEntry+32 ≤ differenceEntry ∧ differenceEntry+40 ≤ correctionEntry := by decide
  exact ⟨⟨(untouched correctionEntry 40 (by omega)).trans img.correction,
    (untouched negativeEntry 32 (by omega)).trans img.negative⟩,
    (untouched differenceEntry 40 (by omega)).trans img.difference⟩

theorem possible {sp slide} (l : Layout sp slide) (a : CPU) (img : Image slide a.mem) (x y : Fp) :
    ∃ s, Start sp slide s x y ∧ DeployRootPair.Outer sp a s := by
  refine ⟨_,DeployRootSegment.placed l img a.reg x y,?_⟩
  intro i hi
  exact (GuardPowerLeaves.outside (GuardPre.write a.mem (sp+168) x) (sp+208) y i (by omega)).trans
    (GuardPowerLeaves.outside a.mem (sp+168) x i (by omega))

#print axioms loaded
#print axioms entered
#print axioms possible
end Fastpq.Security.DeployRootImage
