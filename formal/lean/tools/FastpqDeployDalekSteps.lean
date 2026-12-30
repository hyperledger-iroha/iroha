import FastpqDeployDalekOps
import FastpqDeployDalekAccess

/-! Every successful abstract instruction and block describes the actual
instruction interpreter on all matching inputs. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekDecode (Op reg decode)
open DeployDalekAbstract (A)
open DeployDalekMachine (State size half)
set_option maxRecDepth 20000
set_option maxHeartbeats 3000000

variable {a : A} {σ : Env} {s : State}
variable {abs : DeployDalekAbstract.Calls} {real : DeployDalekCalls.Calls}

theorem Models.op (m : Models a σ s) (pc w : Nat) (kind : Op) :
    Sim a σ (DeployDalekAbstract.op pc w a kind) (DeployDalekMachine.op pc w s kind) := by
  have lt (i : Nat) : reg w i < 32 := Nat.mod_lt _ (by decide)
  cases kind <;> simp only [DeployDalekAbstract.op,DeployDalekMachine.op] <;> intro u
  case loadStore => exact m.single _ _ _
  case pair => exact m.double _ _
  case addr => exact m.address _ _ _
  case plus => exact m.shifted _ _ (lt 5) (fun x => x + (w >>> 10)%4096)
  case minus => exact m.shifted _ _ (lt 5) (fun x => x + size - (w >>> 10)%4096)
  case literal => exact (m.constPut _ _).sim (putClock ..)
  case orX => exact m.orX _ _ _ (lt 16)
  case adds =>
    refine Sim.reuse (m.arbitrary (reg w 0) (s.x (reg w 5) +
      (s.x (reg w 16) <<< ((w >>> 10)%64))%size)) ?_ ?_ ?_ <;> rfl
  all_goals
    first
    | exact m.arbitrary _ _
    | refine Sim.reuse m.same ?_ ?_ ?_ <;> rfl
    | exact Sim.empty _ _ _

theorem Calls.next (calls : Calls abs real) (m : Models a σ s) (pc w : Nat) :
    Sim a σ (DeployDalekAbstract.next abs pc w a) (DeployDalekCalls.next real pc w s) := by
  unfold DeployDalekAbstract.next DeployDalekCalls.next
  cases decode w
  case bl | tail => exact calls.invoke m _ _
  case ret => exact m.same
  all_goals exact m.op _ _ _

theorem Calls.many (calls : Calls abs real) (m : Models a σ s) (pc : Nat)
    (xs : List (Nat × Nat)) :
    Sim a σ (xs.foldlM (fun t (w,i) => DeployDalekAbstract.next abs (pc+4*i) w t) a)
      (xs.foldl (fun t (w,i) => DeployDalekCalls.next real (pc+4*i) w t) s) := by
  induction xs generalizing a σ s with
  | nil => exact m.same
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.foldlM_cons,List.foldl_cons]
    exact Sim.bind (calls.next m (pc+4*i) w) (fun _ mt => ih mt)

theorem Calls.block (calls : Calls abs real) (m : Models a σ s) (pc : Nat) (ws : List Nat) :
    Sim a σ (DeployDalekAbstract.block abs pc ws a) (DeployDalekCalls.block real pc ws s) :=
  calls.many m pc ws.zipIdx

#print axioms Models.op
#print axioms Calls.next
#print axioms Calls.block
end Fastpq.Security.DeployDalekSimulation
