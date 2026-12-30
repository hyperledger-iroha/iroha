import FastpqDeployValidatorDecision

/-! The validator model allows 2176 bytes below the active SP for
diagnostic calls. The two call graphs reserve at most 1840 and 928
bytes. The key and comparison weights must survive the whole workspace. -/
namespace Fastpq.Security.DeployDiagnosticFrame
open WideStack (Stack get put)
open GuardSave (Bank)
open NoritoProof (Bytes)
open DeployWords (weightsEntry oneEntry negativeEntry correctionEntry)
open DeployValidatorInputs (address regs)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

structure Layout (sp slide : Nat) : Prop extends toOpening : DeployOpeningImage.Layout sp slide where
  deep : 2176 ≤ sp+816
  weightSep : slide+weightsEntry+16 ≤ sp+816-2176 ∨ sp+1216 ≤ slide+weightsEntry
  oneSep : slide+oneEntry+16 ≤ sp+816-2176 ∨ sp+1216 ≤ slide+oneEntry
  negativeSep : slide+correctionEntry+40 ≤ sp+816-2176 ∨ sp+1216 ≤ slide+negativeEntry

structure Loaded (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop where
  input : DeployLiftFrame.Loaded key m sp slide r
  ptr : (r 0).toNat+32 ≤ sp+816-2176 ∨ sp+1216 ≤ (r 0).toNat
  weights : get m (slide+weightsEntry) 16 = DeployWords.weights

def install (m : Stack) (sp slide : Nat) (key : Bytes) :=
  DeployLiftFrame.install (put m (slide+weightsEntry) DeployWords.weights) sp slide key

theorem width : DeployWords.weights.length = 16 := rfl
theorem order : oneEntry+16 ≤ weightsEntry ∧ weightsEntry+16 ≤ negativeEntry := by decide

theorem Layout.safeWeights {sp slide : Nat} (l : Layout sp slide) :
    slide+weightsEntry+16 ≤ 2^64 := by
  have := l.safe
  have := order
  have := DeployOpeningImage.order
  omega

/-- The two key locations are farther apart than the 2576-byte workspace.
The higher location is chosen up to and including a touching boundary. -/
theorem separate (sp : Nat) (r : Bank) :
    (regs r sp 0).toNat+32 ≤ sp+816-2176 ∨ sp+1216 ≤ (regs r sp 0).toNat := by
  have ptr : (regs r sp 0).toNat = address sp := by
    exact GuardPowerBytes.repr (by unfold address; split <;> omega)
  rw [ptr]
  unfold address
  split <;> omega

theorem loaded (m : Stack) (sp slide : Nat) (r : Bank) (key : Bytes) (w : key.length = 32) :
    Loaded key (install m sp slide key) sp slide (regs r sp) := by
  refine ⟨DeployLiftFrame.loaded _ _ _ _ _ w,separate sp r,?_⟩
  have early : address sp+32 ≤ slide+weightsEntry := by
    unfold address weightsEntry
    split <;> omega
  have a : DeployWords.unit.length = 40 := rfl
  have b : DeployWords.negative.length = 32 := rfl
  have c : DeployWords.correction.length = 40 := rfl
  have d : DeployWords.difference.length = 40 := rfl
  have e : DeployWords.one.length = 16 := rfl
  have f : DeployWords.curve.length = 40 := rfl
  have g : DeployWords.zero.length = 40 := rfl
  have h : DeployWords.coefficient.length = 40 := rfl
  have j : DeployWords.slope.length = 40 := rfl
  have := DeployOpeningImage.order
  have := DeployLiftFrame.order
  have := order
  unfold install DeployLiftFrame.install DeployOpeningImage.install DeployRootImage.install
    DeployValidatorInputs.install DeployRootSegment.install DeployOpeningImage.literals DeployLiftFrame.literals
  simp (disch := omega) only [AffineFrame.apart]
  exact AffineFrame.read _ _ _ _ width

/-- A transition confined to the diagnostic workspace keeps both inputs
at their original addresses. -/
theorem Loaded.kept {m t : Stack} {sp slide : Nat} {key : Bytes} {r : Bank}
    (h : Loaded key m sp slide r) (l : Layout sp slide)
    (eq : ∀ i, i < sp+816-2176 ∨ sp+1216 ≤ i → t i = m i) :
    get t (r 0).toNat 32 = key ∧ get t (slide+weightsEntry) 16 = DeployWords.weights := by
  have read (p n : Nat) (sep : p+n ≤ sp+816-2176 ∨ sp+1216 ≤ p) : get t p n = get m p n := by
    apply List.map_congr_left
    intro j hj
    have := List.mem_range.mp hj
    exact eq _ (by omega)
  exact ⟨(read _ _ h.ptr).trans h.input.input.keyAt.keyAt,(read _ _ l.weightSep).trans h.weights⟩

#print axioms width
#print axioms order
#print axioms Layout.safeWeights
#print axioms separate
#print axioms loaded
#print axioms Loaded.kept
end Fastpq.Security.DeployDiagnosticFrame
