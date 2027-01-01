import FastpqDeployGroupHelperInput

/-! Execute the final extended addition with X22 = X23. Every block
carries forward its register bank, carry bit and the updated process.
The four output fields agree with the point seen by the inversion. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open GroupOps (State)
open GroupSchedule (Memory frame)
open GroupPointBase (Extended)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000

def point (h : Nat) (m : Process) (regs : State) (p q : Extended) : Option (Process × State) := do
  let start ← project h m p q
  GroupSites.epadd.foldlM (step h) (start,regs)

def result (mem : Memory) : Extended := ⟨mem 22 0,mem 22 32,mem 22 64,mem 22 96⟩

theorem finalFields (p q : Extended) (scratch : Nat → GroupScan.Field) (regs : State) :
    result (GroupSites.epadd.foldl assign (frame p q scratch)) = GroupPoint.epadd p q := by
  have add := GroupSchedule.addition (fun _ _ => regs) p q scratch true false
  rw [GroupSchedule.registers] at add
  exact add

def ReadPoint (h : Nat) (m : Process) (r : Extended) : Prop :=
  getField m (h+352) = some r.x ∧ getField m (h+384) = some r.y ∧
  getField m (h+416) = some r.z ∧ getField m (h+448) = some r.w

theorem readPoint {h : Nat} {m : Process} {mem : Memory} (reads : Represents h m mem) :
    ReadPoint h m (result mem) := by
  exact ⟨reads 22 0 (by decide),reads 22 32 (by decide),reads 22 64 (by decide),
    reads 22 96 (by decide)⟩

theorem point_eq {h : Nat} {m : Process} (access : Allowed h m) {p q : Extended}
    (hp : PointFits p) (hq : PointFits q) (regs : State) :
    ∃ z, point h m regs p q = some z ∧ Writes h m z.1 ∧ ReadPoint h z.1 (GroupPoint.epadd p q) := by
  obtain ⟨start,scratch,init,u,inputs⟩ := projected access hp hq
  obtain ⟨z,calls,w,output⟩ := run_eq (u.allowed access) inputs regs GroupSites.epadd epadd_permitted
  have done := readPoint output
  rw [finalFields _ _ _ regs] at done
  refine ⟨z,?_,u.trans w,done⟩
  rw [point,init]
  exact calls

#print axioms finalFields
#print axioms readPoint
#print axioms point_eq
end Fastpq.Security.DeployGroup.Helper
