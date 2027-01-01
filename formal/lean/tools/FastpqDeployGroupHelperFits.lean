import FastpqGroupSchedule
import FastpqGroupWindows

/-! Word widths for the instructions used by the last extended addition.
The properties below concern four machine words per field element. They
do not require an on-curve input or a canonical representative. -/
namespace Fastpq.Security.DeployGroup
open GroupPointBase (Extended times)
open GroupScan (Field)
open GroupWords (Fits)
open GroupWindows (applyCall loaded)
set_option maxRecDepth 20000
set_option maxHeartbeats 600000

def HelperKind (k : GroupSites.Kind) : Prop :=
  k = .plus ∨ k = .minus ∨ k = .twice ∨ k = .constant ∨ k = .product

private theorem addFits (x y : Field) (hx : Fits x) (hy : Fits y) :
    Fits (GroupLinear.add x y) := by
  unfold GroupLinear.add
  refine (GroupLinear.sum_eq _ _ (GroupLinear.sum_eq x y hx hy).1 ?_).1
  split <;> unfold Fits GroupLinear.low <;> decide

private theorem subFits (x y : Field) (hx : Fits x) (hy : Fits y) :
    Fits (GroupLinear.sub x y) := by
  unfold GroupLinear.sub
  refine (GroupLinear.diff_eq _ _ (GroupLinear.diff_eq x y hx hy).1 ?_).1
  split <;> unfold Fits GroupLinear.low <;> decide

theorem helperFits {k : GroupSites.Kind} (kind : HelperKind k)
    {x y : Field} (hx : Fits x) (hy : Fits y) (regs : GroupOps.State) :
    Fits ((GroupSites.code k).foldl (GroupOps.step x y) regs).out := by
  rcases kind with rfl|rfl|rfl|rfl|rfl
  · change Fits (GroupOps.run GroupBlocks.plus regs x y)
    rw [GroupBlocks.plus_eq]
    exact addFits x y hx hy
  · change Fits (GroupOps.run GroupBlocks.minus regs x y)
    rw [GroupBlocks.minus_eq]
    exact subFits x y hx hy
  · change Fits (GroupOps.run GroupBlocks.twice regs x y)
    rw [GroupBlocks.twice_eq]
    exact addFits x x hx hx
  · change Fits (GroupOps.run GroupBlocks.constant regs x y)
    rw [GroupBlocks.constant_eq]
    unfold Fits
    decide +kernel
  · change Fits (GroupOps.run GroupBlocks.product regs x y)
    rw [GroupBlocks.product_eq]
    exact (GroupReduce.weak (GroupProduct.correct x y hx hy)).1

def PointFits (p : Extended) : Prop := Fits p.x ∧ Fits p.y ∧ Fits p.z ∧ Fits p.w

private theorem carryWord (x y c : Nat) : (WideLimbs.adcs x y c).1 < 2^64 :=
  Nat.mod_lt _ (by decide)

/-- The final four adds have word-sized outputs even when modeling
an arbitrary incoming stack, before any restriction on point values. -/
private theorem fieldProductFits (a b : Field) : Fits (times a b) := by
  suffices ∀ f : GroupFold.Pending, Fits (GroupReduce.accumulate false f).1 from
    this (GroupFold.first (GroupProduct.product a b).1 (GroupProduct.product a b).2)
  intro f
  unfold GroupReduce.accumulate Fits
  exact ⟨carryWord _ _ _,carryWord _ _ _,carryWord _ _ _,carryWord _ _ _⟩

private theorem fieldChoiceFits (a b c : Field) : Fits (if true then times a b else c) :=
  fieldProductFits a b

private theorem fullFits (p : Extended) : PointFits (GroupDouble.epdouble p) := by
  unfold PointFits GroupDouble.epdouble GroupDouble.run
  exact ⟨fieldProductFits _ _,fieldProductFits _ _,fieldProductFits _ _,fieldChoiceFits _ _ p.w⟩

private theorem mixedFits (s : GroupLookup.Stack) : PointFits (GroupWindows.mixed s) := by
  unfold PointFits GroupWindows.mixed GroupPoint.pepadd
  exact ⟨fieldProductFits _ _,fieldProductFits _ _,fieldProductFits _ _,fieldProductFits _ _⟩

theorem epaddFits (p q : Extended) : PointFits (GroupPoint.epadd p q) := by
  unfold PointFits GroupPoint.epadd
  exact ⟨fieldProductFits _ _,fieldProductFits _ _,fieldProductFits _ _,fieldProductFits _ _⟩

private theorem fullOutput (f : GroupBuild.Frame) :
    PointFits (loaded (applyCall f .fullDouble).cells) ∧
    GroupVariable.loaded (applyCall f .fullDouble).cells = GroupVariable.loaded f.cells := by
  let d := GroupDouble.epdouble (loaded f.cells)
  have put := GroupWindows.stored f.cells d
  refine ⟨?_,put.2.2.1⟩
  change PointFits (loaded (GroupWindows.put f.cells d))
  rw [put.1]
  exact fullFits (loaded f.cells)

private theorem partialKeep (f : GroupBuild.Frame) :
    GroupVariable.loaded (applyCall f .partialDouble).cells = GroupVariable.loaded f.cells :=
  (GroupWindows.stored f.cells (GroupDouble.pdouble (loaded f.cells))).2.2.1

private theorem combinedOutput (f : GroupBuild.Frame) :
    PointFits (GroupVariable.loaded (applyCall f .combine).cells) := by
  change PointFits (GroupVariable.loaded
    (GroupVariable.store f.cells (GroupWindows.mixed f.cells)))
  rw [(GroupVariable.stored _ _).1]
  exact mixedFits f.cells

/-- The mixed addition writes all four variable fields, including W.
The subsequent doubles preserve them, and the full double writes
all four accumulator fields before the final in-place addition. -/
theorem lastInputsFit (f : GroupBuild.Frame) :
    let last := (GroupWindows.after.take 4).foldl applyCall f
    PointFits (loaded last.cells) ∧ PointFits (GroupVariable.loaded last.cells) := by
  let a := applyCall f .partialDouble
  let b := applyCall a .combine
  let c := applyCall b .partialDouble
  have ready := fullOutput c
  have saved := ready.2.trans (partialKeep b)
  have eq := congrArg PointFits saved
  exact ⟨ready.1,eq.mpr (combinedOutput a)⟩

#print axioms helperFits
#print axioms epaddFits
#print axioms lastInputsFit
end Fastpq.Security.DeployGroup
