import FastpqDeployDalekCallerStack

/-! The two halves of the original key are staged at FP minus 48.
Normalize the address registers and read the staged bytes from the
caller stack. Other live scalar registers retain their incoming values. -/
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
variable {a : CPU}

def stagedBank (r : Bank) : Bank := fun i =>
  if i = 0 then (top+336).toUInt64
  else if i = 8 then (top+168).toUInt64
  else if i = 29 then (top+384).toUInt64
  else if i = 30 then (site 32).toUInt64
  else if i = 31 then top.toUInt64
  else r i

def stage (a : CPU) : CPU :=
  {a with mem := GuardCopy.stage a.mem a.sp (a.reg 19).toNat}

def beginCall (a : CPU) (q : Array Nat) (c z : Bool) :=
  frame (stagedBank a.reg) (snapshot (stage a)) q c z

theorem keyRange (h : DeployDiagnosticBody.Input slide a k) :
    Ready (snapshot (stage a)) (top+336) 32 ∧
      bytes (snapshot (stage a)) (top+336) 32 = k := by
  have arg := GuardCopy.arguments a.mem a.sp (a.reg 19).toNat
  have key : get (stage a).mem (a.sp+336) 32 = k := by
    rw [← arg.1];exact arg.2.2.2.trans h.got
  have range (i : Nat) (hi : i < 32) :
      read (snapshot (stage a)) (top+336+i) = some ((stage a).mem (a.sp+336+i)) := by
    rw [snapshotRead _ _ (by unfold top;omega)]
    have low : top ≤ a.sp := h.low
    rw [show (stage a).sp = a.sp from rfl,← Nat.add_assoc,← Nat.add_assoc,Nat.sub_add_cancel low]
  constructor
  · intro i hi
    rw [range i hi];rfl
  · refine Eq.trans ?_ key
    apply List.map_congr_left
    intro i hi
    rw [range i (List.mem_range.mp hi)];rfl

theorem started (h : DeployDiagnosticBody.Input slide a k)
    (q : Array Nat) (width : q.size = 32) (c z : Bool) :
    Input k (beginCall a q c z) ∧ (beginCall a q c z).x 19 = (a.reg 19).toNat := by
  have read (i : Nat) (ok : i < 32) :
      (beginCall a q c z).raw i = (stagedBank a.reg i).toNat := frameRead i ok
  have range := keyRange h
  exact ⟨⟨⟨⟨frameWidth ..,frameBound (stagedBank a.reg) (snapshot (stage a)) q c z,rfl,snapshotSize _,(read 31 (by decide)).trans rfl⟩,
    (read 0 (by decide)).trans rfl,(read 8 (by decide)).trans rfl,range.1⟩,width,range.2,
    (read 30 (by decide)).trans rfl⟩,read 19 (by decide)⟩

#print axioms keyRange
#print axioms started
end Fastpq.Security.DeployDalekCaller
