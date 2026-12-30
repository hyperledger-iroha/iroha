import FastpqDeployDalekCallerStack

/-! Re-enter the instruction model after the canonical call. Its scalar
registers and memory are read back from the caller. The vector bank and
condition codes can take any values at the handoff. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}
variable {b : CPU}

structure Volatile where
  vectors : Array Nat
  width : vectors.size = 32
  c : Bool
  z : Bool

def resume (b : CPU) (v : Volatile) :=
  (frame b.reg (snapshot b) v.vectors v.c v.z).base 31 top

private theorem activate (g : s.g.size = 32) (b : Bounded s) (ok : s.ok = true)
    (m : s.mem.size = 2560) (x : s.raw 0 = ptr) :
    DeployDalekAbi.Entry (s.base 31 top) ∧ (s.base 31 top).x 0 = ptr := by
  have sp : (s.base 31 top).raw 31 = top :=
    (changed s 31 top (by omega)).trans (Nat.mod_eq_of_lt (by decide))
  have val : (s.base 31 top).raw 0 = ptr := (other s 31 0 top (by decide)).trans x
  exact ⟨⟨(sized s 31 top).trans g,b.base 31 top,ok,m,sp⟩,val⟩

theorem resumed (b : CPU) (v : Volatile) :
    DeployDalekAbi.Entry (resume b v) ∧ (resume b v).x 0 = (b.reg 0).toNat :=
  activate (s := frame b.reg (snapshot b) v.vectors v.c v.z)
    (frameWidth ..) (frameBound _ _ _ _ _) rfl (snapshotSize b) (frameRead 0 (by decide))

def inspect (s : State) := conclude (compareXY s)
def orderBit (s : State) := ((inspect (pointEntry s)).x 0).toUInt32

structure Tested (p : Bytes) (s : State) : Prop where
  point : DeployDalekAbi.Point (pointEntry s)
  inspected : DeployDalekAbi.Inspection (pointEntry s) (compareXY (pointEntry s)) (inspect (pointEntry s))
  q : (inspect (pointEntry s)).q.size = 32
  lr : (inspect (pointEntry s)).x 30 = site 55
  result : orderBit s = DeployDalekProjection.order p

theorem tested (b : CPU) (v : Volatile) (low : top ≤ b.sp) : Tested (get b.mem b.sp 160) (resume b v) := by
  have e := (resumed b v).1
  have a := DeployDalekCopy.point _ e.sp e.width
  obtain ⟨ready,image⟩ := snapshotRange b low
  have data : (pointEntry (resume b v)).mem = snapshot b := a.mem
  rw [← data] at ready image
  have entry : DeployDalekAbi.Entry (pointEntry (resume b v)) :=
    ⟨a.g,a.bounded e.regs,a.ok.trans e.ok,(congrArg Array.size data).trans (snapshotSize b),a.sp⟩
  have pt : DeployDalekAbi.Point (pointEntry (resume b v)) := ⟨entry,a.x0,ready⟩
  have q : (pointEntry (resume b v)).q.size = 32 := by rw [a.q];exact v.width
  have done := DeployDalekAbi.small pt
  exact ⟨pt,done,(DeployDalekAbi.smallQ _).trans q,
    (retained done.preserved 30 (by decide) (by decide)).trans a.lr,
    DeployDalekFlow.pointResult pt q _ (by simp only [WideStack.get,List.length_map,List.length_range]) image⟩

#print axioms resumed
#print axioms tested
end Fastpq.Security.DeployDalekCaller
