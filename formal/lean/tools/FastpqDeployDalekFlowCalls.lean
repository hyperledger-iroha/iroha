import FastpqDeployDalekFlowOps

/-! Compose input equality across transfers, including the nested
link-register assignment and the tail branch. -/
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

def Sound (abs : Calls) (real : DeployDalekCalls.Calls) :=
  ∀ {a s t} pc, Rel a s t → Sim (abs pc a) (real pc s) (real pc t)

variable {abs : Calls} {real : DeployDalekCalls.Calls}

theorem Sim.checked {r : Option T} (h : Sim r s t) (p q : Bool) :
    Sim r (s.check p) (t.check q) := fun _ e => (h _ e).checked p q

theorem Sound.noneLeft : Sound DeployDalekFlow.noneLeft DeployDalekCalls.noneLeft :=
  fun _ _ => Sim.empty _ _

theorem Sound.invoke (call : Sound abs real) (m : Rel a s t) (pc w : Nat) :
    Sim (DeployDalekFlow.invoke abs pc w a) (DeployDalekCalls.invoke real pc w s)
      (DeployDalekCalls.invoke real pc w t) := by
  unfold DeployDalekFlow.invoke DeployDalekCalls.invoke
  split
  · exact (call _ (m.constPut _ _)).checked _ _
  · exact (call _ m).checked _ _

theorem Sound.next (call : Sound abs real) (m : Rel a s t) (pc w : Nat) :
    Sim (DeployDalekFlow.next abs pc w a) (DeployDalekCalls.next real pc w s)
      (DeployDalekCalls.next real pc w t) := by
  unfold DeployDalekFlow.next DeployDalekCalls.next
  cases decode w
  case bl | tail => exact call.invoke m _ _
  case ret => exact m.sim
  all_goals exact m.op _ _ _

theorem Sound.many (call : Sound abs real) (m : Rel a s t) (pc : Nat)
    (xs : List (Nat × Nat)) :
    Sim (xs.foldlM (fun u (w,i) => DeployDalekFlow.next abs (pc+4*i) w u) a)
      (xs.foldl (fun u (w,i) => DeployDalekCalls.next real (pc+4*i) w u) s)
      (xs.foldl (fun u (w,i) => DeployDalekCalls.next real (pc+4*i) w u) t) := by
  induction xs generalizing a s t with
  | nil => exact m.sim
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.foldlM_cons,List.foldl_cons]
    exact Sim.bind (call.next m (pc+4*i) w) (fun _ h => ih h)

theorem Sound.block (call : Sound abs real) (m : Rel a s t) (pc : Nat) (ws : List Nat) :
    Sim (DeployDalekFlow.block abs pc ws a) (DeployDalekCalls.block real pc ws s)
      (DeployDalekCalls.block real pc ws t) :=
  call.many m pc ws.zipIdx

#print axioms Sound.invoke
#print axioms Sound.next
#print axioms Sound.block
end Fastpq.Security.DeployDalekFlow
