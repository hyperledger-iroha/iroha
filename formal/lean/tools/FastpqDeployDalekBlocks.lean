import FastpqDeployDalekIteration
import FastpqDeployDalekInitial

/-! Discharge the count guard from the modeled W1 value. Use the
branch trace to justify the effect of the loop, then compose the call
hierarchy and both exits of the decompression branch. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekDecode (Op reg decode)
open DeployDalekAbstract (A)
open DeployDalekMachine (State size half)
set_option maxRecDepth 20000
set_option maxHeartbeats 3000000

variable {a : A} {σ : Env} {s : State}
variable {abs : DeployDalekAbstract.Calls} {real : DeployDalekCalls.Calls}

open DeployDalekWords
open DeployWords (decompress decompressEntry)
open NoritoProof (Bytes)

theorem Models.squares (m : Models a σ s) :
    Sim a σ (DeployDalekAbstract.squares a) (DeployDalekCalls.squares s) := by
  rw [DeployDalekLoop.squares]
  unfold DeployDalekAbstract.squares
  by_cases guardOK : a.x 1 < size ∧ 0 < a.x 1%half ∧ a.x 1%half ≤ 100
  · have eq := (m.x 1 (by decide)).known guardOK.1
    have pos := guardOK.2.1
    have bound := guardOK.2.2
    rw [eq] at pos bound
    have check : (s.x 1%half != 0 && decide (s.x 1%half ≤ 100)) = true := by
      simp [Nat.ne_of_gt pos,bound]
    simp only [guard,guardOK]
    refine Sim.bind (Calls.noneLeft.block m powLastEntry (powLast.take 5)) ?_
    intro b τ _ mb
    have mc : Models b τ (DeployDalekLoop.start s) := mb.checked check
    have frame := (DeployDalekLoop.loop s m.width pos).2.frame
    intro u
    refine Sim.bind (mc.repeated (s.x 1%half) frame) ?_
    intro c ρ _ md
    exact Calls.noneLeft.block md _ _
  · intro h
    simp [guard,guardOK] at h
    cases h

theorem Calls.leaves : Calls DeployDalekAbstract.leaves DeployDalekCalls.leaves := by
  intro a σ s pc m
  unfold DeployDalekAbstract.leaves DeployDalekCalls.leaves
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

theorem Calls.fields : Calls DeployDalekAbstract.fields DeployDalekCalls.fields := by
  intro a σ s pc m
  unfold DeployDalekAbstract.fields DeployDalekCalls.fields
  split
  · exact leaves.block m _ _
  split
  · exact leaves.block m _ _
  · exact leaves pc m

theorem Calls.ratio : Calls DeployDalekAbstract.ratio DeployDalekCalls.ratio := by
  intro a σ s pc m
  unfold DeployDalekAbstract.ratio DeployDalekCalls.ratio
  split
  · exact fields.block m _ _
  · exact fields pc m

theorem Calls.curve : Calls DeployDalekAbstract.curve DeployDalekCalls.curve := by
  intro a σ s pc m
  unfold DeployDalekAbstract.curve DeployDalekCalls.curve
  split
  · exact ratio.block m _ _
  · exact ratio pc m

theorem start (key : Bytes) (h : key.length = 32) :
    Sim DeployDalekAbstract.keyFrame (fun _ => 0) DeployDalekAbstract.start
      (DeployDalekCalls.start (DeployDalekCalls.keyFrame key)) :=
  Calls.curve.block (keyFrame key h) _ _

def taken (s : State) := decide (s.x 8%half ≠ 0)

theorem Models.finish (m : Models a σ s) :
    Sim a σ (DeployDalekAbstract.finish a (taken s)) (DeployDalekCalls.finish s) := by
  unfold DeployDalekAbstract.finish DeployDalekCalls.finish taken
  by_cases zero : s.x 8%half = 0
  · simp only [zero,ne_eq,not_true_eq_false,decide_false,Bool.false_eq_true,↓reduceIte]
    refine Sim.bind (Calls.curve.next m (decompressEntry+304) decompress[76]!) ?_
    intro b τ _ mb
    exact Calls.curve.block mb _ _
  · simp only [zero,ne_eq,not_false_eq_true,decide_true,↓reduceIte]
    refine Sim.bind (Calls.curve.block m (decompressEntry+48) ((decompress.drop 12).take 63)) ?_
    intro b τ _ mb
    exact Calls.curve.block mb _ _

theorem compareXY (p : Bytes) (h : p.length = 160) :
    Sim DeployDalekAbstract.pointFrame (fun _ => 0) DeployDalekAbstract.compareXY
      (DeployDalekCalls.compareXY (DeployDalekCalls.pointFrame p)) :=
  Calls.fields.block (pointFrame p h) _ _

theorem Models.conclude (m : Models a σ s) :
    Sim a σ (DeployDalekAbstract.conclude a) (DeployDalekCalls.conclude s) :=
  Calls.fields.block m _ _

#print axioms Models.squares
#print axioms Calls.curve
#print axioms start
#print axioms Models.finish
#print axioms Models.conclude
end Fastpq.Security.DeployDalekSimulation
