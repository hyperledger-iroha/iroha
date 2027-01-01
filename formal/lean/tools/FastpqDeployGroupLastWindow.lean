import FastpqDeployGroupHelperFits
import FastpqDeployGroupOperands

/-! Locate the final in-place addition in the deployed window schedule
and recover its exact output from the stack used by the final products. -/
namespace Fastpq.Security.DeployGroup
open GroupBuild (Frame)
open GroupLookup (Stack)
open GroupWindows (before after beginCalls applyCall reuse loaded)
set_option maxRecDepth 25000
set_option maxHeartbeats 650000

theorem program_text :
    program GroupText.text = some (beginCalls,before,after,63) := by
  obtain ⟨a,b,c⟩ := GroupWindows.sites
  have cost : GroupFlow.analyze (GroupDecode.scan 0 GroupText.text) = some GroupFlow.exactCost := by
    rw [GroupDecode.projected,GroupFlow.counted]
  simp only [program,bind,Option.bind_some,guard,GroupWindows.code,↓reduceIte,pure,
    a,b,c,cost,GroupFlow.exactCost]

/-- Use the second table and digit 0 after the first 62 lower windows.
Stop before the final call to epadd, with X22 and X23 sharing the
accumulator and X24 naming the mixed entry. -/
def lastFrame (first later : List Nat) (table : Stack) : Frame :=
  let prev := windows first later beginCalls before after table 62
  let t := before.foldl applyCall (reuse table prev)
  (after.take 4).foldl applyCall (select later t 0)

theorem lastFrameFits (first later : List Nat) (table : Stack) :
    PointFits (loaded (lastFrame first later table).cells) ∧
    PointFits (GroupVariable.loaded (lastFrame first later table).cells) := by
  let prev := windows first later beginCalls before after table 62
  let t := before.foldl applyCall (reuse table prev)
  exact lastInputsFit (select later t 0)

private theorem finalCall (f : Frame) :
    after.foldl applyCall f = applyCall ((after.take 4).foldl applyCall f) .accumulate := rfl

theorem last_accumulate (first later : List Nat) (table : Stack) :
    windows first later beginCalls before after table 63 =
      applyCall (lastFrame first later table) .accumulate := by
  rw [windows]
  exact finalCall _

private theorem kept (s : Stack) {p : GroupPointBase.Extended} (ok : PointFits p) :
    loaded (InvMachine.run (InvSetup.run (GroupWindows.put s p))) = p := by
  have written := (GroupWindows.stored s p).1
  have bound : GroupWords.Fits (loaded (GroupWindows.put s p)).z := by
    rw [written]
    exact ok.2.2.1
  exact (InvMachine.slots _ bound).2.1.trans written

private theorem accumulate_cells (f : Frame) :
    (applyCall f .accumulate).cells = GroupWindows.put f.cells
      (GroupPoint.epadd (loaded f.cells) (GroupVariable.loaded f.cells)) := rfl

private theorem preserved (f : Frame) :
    loaded (InvMachine.run (InvSetup.run (applyCall f .accumulate).cells)) =
      GroupPoint.epadd (loaded f.cells) (GroupVariable.loaded f.cells) := by
  rw [accumulate_cells]
  exact kept _ (epaddFits _ _)

/-- The X and Y operands at 160 and 192, as well as Z and W at 224
and 256, survive inversion exactly as the last addition wrote them. -/
theorem lastXY (first later : List Nat) (table : Stack) :
    loaded (InvMachine.run (InvSetup.run
      (windows first later beginCalls before after table 63).cells)) =
      GroupPoint.epadd (loaded (lastFrame first later table).cells)
        (GroupVariable.loaded (lastFrame first later table).cells) := by
  rw [last_accumulate]
  exact preserved _

#print axioms program_text
#print axioms lastFrameFits
#print axioms last_accumulate
#print axioms lastXY
end Fastpq.Security.DeployGroup
