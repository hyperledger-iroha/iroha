import FastpqDeployDalekMatchPaths
import FastpqDeployDalekExecution

/-! Shared memory for the two diagnostics. Start with any mixture of
initialized and uninitialized bytes, write the key and decompress it.
If present, copy the 160 point bytes inside that same memory and run
the comparison routine. Registers are set up separately at each entry.
TODO: relate both entry register files and the intervening caller
instructions to a single execution on the loaded node's addresses. -/
namespace Fastpq.Security.DeployDalekShared
open DeployDalekMachine (Mem State load write)
open DeployDalekCalls (top tag payload preserved compareXY inspect start finish)
open DeployDalekExtension (Ext Match empty)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

def initial (m : Mem) (data : Bytes) (p : Nat) :=
  let s : State := {mem := write m p data}
  ((s.base 31 top).put 0 p).put 30 0x100000004

def keyFrame (m : Mem) (k : Bytes) := (initial m k (top+336)).put 8 (top+168)
def pointFrame (s : State) := initial s.mem (payload s) top
def decompress (m : Mem) (k : Bytes) := finish (start (keyFrame m k))

def measure (s : State) : Option (UInt64 × UInt32) :=
  if tag s = 0 then some (0,0)
  else if (load s.mem (top+176) 160).2 then
    (inspect (pointFrame s) (compareXY (pointFrame s))).map fun b => (1,b)
  else none

def diagnostic (m : Mem) (k : Bytes) : Option (UInt64 × UInt32) :=
  let frame := keyFrame m k
  let s := decompress m k
  if k.length = 32 ∧ s.ok ∧ preserved frame s ∧
      (load s.mem (top+168) 8).2 ∧ tag s ≤ 1 then measure s
  else none

theorem entry (m : Mem) (h : m.size = 2560) (data : Bytes) (p : Nat) :
    Match (DeployDalekCalls.initial data p) (initial m data p) := by
  have base : Match ({mem := write (Array.replicate 2560 none) p data} : State)
      ({mem := write m p data} : State) :=
    ⟨rfl,rfl,rfl,rfl,rfl,(empty m h).write p data⟩
  exact ((base.base 31 top).put 0 p).put 30 0x100000004

theorem stages (m : Mem) (h : m.size = 2560) (k : Bytes) (w : k.length = 32) :
    Match (DeployDalekCalls.keyFrame k) (keyFrame m k) ∧
    Match (DeployDalekCalls.decompressed k) (decompress m k) := by
  have init := (entry m h k (top+336)).put 8 (top+168)
  exact ⟨init,init.decompress (DeployDalekSimulation.complete k w).ok⟩

theorem copy {s t : State} (h : Match s t) (capacity : s.mem.size = 2560)
    (ready : (load s.mem (top+176) 160).2 = true) :
    Match (DeployDalekCalls.pointFrame (payload s)) (pointFrame t) := by
  have p : payload t = payload s := h.mem.bytes _ _ ready
  rw [pointFrame,p]
  exact entry t.mem (h.mem.size.symm.trans capacity) (payload s) top

theorem measured {s t f : State} (h : Match s t) (ok : DeployDalekSimulation.Complete f s) :
    DeployDalekShared.measure t = some (DeployDalekTotal.answer s) := by
  have p : tag t = tag s := congrArg Prod.fst (h.mem.load _ _ ok.option)
  rcases ok.status with z|⟨one,ready⟩
  · simp only [DeployDalekShared.measure,DeployDalekTotal.answer,p,z,↓reduceIte]
  · have len : (payload s).length = 160 := by
      simp only [payload,DeployDalekMachine.bytes,List.length_map,List.length_range]
    obtain ⟨b,hb⟩ := DeployDalekSimulation.small (payload s) len
    have q := copy h ok.capacity ready
    have result := q.inspect q hb
    have eq := DeployDalekProjection.inspection (payload s) hb
    simp only [DeployDalekShared.measure,DeployDalekTotal.answer,p,one,Nat.one_ne_zero,
      h.mem.load _ _ ready,ready,↓reduceIte,result,eq,Option.map_some]

theorem exactResult (m : Mem) (h : m.size = 2560) (k : Bytes) (w : k.length = 32) :
    diagnostic m k = some (DeployDalekTotal.answer (DeployDalekCalls.decompressed k)) := by
  obtain ⟨frame,r⟩ := stages m h k w
  have ok := DeployDalekSimulation.complete k w
  have p : tag (decompress m k) = tag (DeployDalekCalls.decompressed k) :=
    congrArg Prod.fst (r.mem.load _ _ ok.option)
  simp only [diagnostic,w,← r.ok,ok.ok,← frame.preserved r,ok.preserved,
    r.mem.load _ _ ok.option,ok.option,p,DeployDalekTotal.bounded ok,and_self,↓reduceIte]
  exact measured r ok

theorem agrees (m : Mem) (h : m.size = 2560) (k : Bytes) :
    diagnostic m k = DeployDalekCalls.diagnostic k := by
  by_cases w : k.length = 32
  · rw [exactResult m h k w,DeployDalekTotal.exactResult k w]
  · simp only [diagnostic,DeployDalekCalls.diagnostic,w,false_and,↓reduceIte]

#print axioms entry
#print axioms stages
#print axioms copy
#print axioms measured
#print axioms exactResult
#print axioms agrees
end Fastpq.Security.DeployDalekShared
