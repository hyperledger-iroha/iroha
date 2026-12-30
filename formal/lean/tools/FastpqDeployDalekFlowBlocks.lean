import FastpqDeployDalekFlowCalls
import FastpqDeployDalekFlowLoop
import FastpqDeployDalekBlocks

/-! Propagate equality across the loop guard and the full call tree.
The two runs choose the same length and take the same decompression branch. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

variable {a b : T} {s t u v : State} {x y z i : Nat}


private theorem guarded (m : Rel a s t) (n : Nat) (l : s.x 1 = x) (r : t.x 1 = x)
    (c : Bool) (h : need.all (fun i => a.r i) = true) (len : x%half = n) :
    Rel (result a) (DeployDalekCalls.repeatBody n (s.check c))
      (DeployDalekCalls.repeatBody n (t.check c)) := by
  have lc : (s.check c).x 1 = s.x 1 := rfl
  have rc : (t.check c).x 1 = t.x 1 := rfl
  exact (m.checked c c).loop n
    ((congrArg (·%half) (lc.trans l)).trans len)
    ((congrArg (·%half) (rc.trans r)).trans len) h

theorem Rel.squares (m : Rel a s t) :
    Sim (squares a) (DeployDalekCalls.squares s) (DeployDalekCalls.squares t) := by
  unfold DeployDalekFlow.squares DeployDalekCalls.squares
  by_cases h : a.r 1 = true
  · have eq := m.clean 1 (by decide) h
    rw [← eq]
    simp only [guard,h]
    refine Sim.bind (Sound.noneLeft.block m powLastEntry (powLast.take 5)) ?_
    intro b mb
    by_cases good : need.all (fun i => b.r i) = true
    · simp only [good,↓reduceIte]
      let n := s.x 1%half
      let c := n != 0 && decide (n ≤ 100)
      have left := (DeployDalekLoop.entered s).2
      have right := (DeployDalekLoop.entered t).2.trans eq.symm
      have mr := guarded mb n left right c good rfl
      exact Sound.noneLeft.block mr _ _
    · intro u e
      simp only [good] at e
      cases e
  · intro u e
    simp [guard,h] at e
    cases e

theorem Sound.leaves : Sound DeployDalekFlow.leaves DeployDalekCalls.leaves := by
  intro a s t pc m
  unfold DeployDalekFlow.leaves DeployDalekCalls.leaves
  split
  · exact noneLeft.block m _ _
  split
  · exact noneLeft.block m _ _
  split
  · exact noneLeft.block m _ _
  split
  · exact noneLeft.block m _ _
  split
  · exact m.squares
  · exact noneLeft pc m

theorem Sound.fields : Sound DeployDalekFlow.fields DeployDalekCalls.fields := by
  intro a s t pc m
  unfold DeployDalekFlow.fields DeployDalekCalls.fields
  split
  · exact leaves.block m _ _
  split
  · exact leaves.block m _ _
  · exact leaves pc m

theorem Sound.ratio : Sound DeployDalekFlow.ratio DeployDalekCalls.ratio := by
  intro a s t pc m
  unfold DeployDalekFlow.ratio DeployDalekCalls.ratio
  split
  · exact fields.block m _ _
  · exact fields pc m

theorem Sound.curve : Sound DeployDalekFlow.curve DeployDalekCalls.curve := by
  intro a s t pc m
  unfold DeployDalekFlow.curve DeployDalekCalls.curve
  split
  · exact ratio.block m _ _
  · exact ratio pc m


theorem Rel.start (m : Rel key s t) :
    Sim DeployDalekFlow.start (DeployDalekCalls.start s) (DeployDalekCalls.start t) :=
  Sound.curve.block m _ _

theorem Rel.finish (m : Rel a s t) (sel : a.r 8 = true) :
    Sim (DeployDalekFlow.finish a (DeployDalekSimulation.taken s))
      (DeployDalekCalls.finish s) (DeployDalekCalls.finish t) := by
  unfold DeployDalekFlow.finish DeployDalekCalls.finish DeployDalekSimulation.taken
  rw [← m.clean 8 (by decide) sel]
  by_cases zero : s.x 8%half = 0
  · simp only [zero,ne_eq,not_true_eq_false,decide_false,Bool.false_eq_true,↓reduceIte]
    refine Sim.bind (Sound.curve.next m (decompressEntry+304) decompress[76]!) ?_
    intro b mb
    exact Sound.curve.block mb _ _
  · simp only [zero,ne_eq,not_false_eq_true,decide_true,↓reduceIte]
    refine Sim.bind (Sound.curve.block m (decompressEntry+48) ((decompress.drop 12).take 63)) ?_
    intro b mb
    exact Sound.curve.block mb _ _

theorem Rel.compare (m : Rel point s t) :
    Sim comparison (DeployDalekCalls.compareXY s) (DeployDalekCalls.compareXY t) :=
  Sound.fields.block m _ _

theorem Rel.conclude (m : Rel a s t) :
    Sim (last a) (DeployDalekCalls.conclude s) (DeployDalekCalls.conclude t) :=
  Sound.fields.block m _ _

#print axioms Rel.squares
#print axioms Sound.curve
#print axioms Rel.start
#print axioms Rel.finish
#print axioms Rel.compare
#print axioms Rel.conclude
end Fastpq.Security.DeployDalekFlow
