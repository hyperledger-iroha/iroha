import FastpqDeployPadReturnSpace

/-! Successful platform calls can change byte values while retaining
all access decisions. Carry the installed permissions for the callee
saves, group and helper workspaces and tagged result across arbitrary call batches. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open PlatformProcess (bytes allow)
open DeployService (place)
open DeployBind (Dispatch)
open PlatformExec (Job)
set_option maxRecDepth 16000
set_option maxHeartbeats 600000

private theorem invoke_allow {m out : Process} {lr pc : Nat} {j : Job}
    (h : DeployService.invoke m lr pc j = some out) : allow out = allow m := by
  unfold DeployService.invoke at h
  rw [PlatformProcess.run_eq (m:=m) (s:=DeployService.start (bytes m) lr j) rfl] at h
  obtain ⟨result,run,done⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨v,_,rfl⟩ := Option.map_eq_some_iff.mp run
  obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp done
  change some (PlatformProcess.replace m v.mem) = some out at eq
  rw [← Option.some.inj eq,PlatformProcess.allow_replace]

theorem batch_allow {m out : Process} {s : Nat} {xs : List (Dispatch × Job)}
    (h : DeployCaller.batch s m xs = some out) : allow out = allow m := by
  induction xs generalizing m with
  | nil =>
    rw [DeployCaller.batch] at h
    rw [Option.some.inj h]
  | cons x xs ih =>
    obtain ⟨q,j⟩ := x
    rw [DeployCaller.batch] at h
    obtain ⟨t,first,rest⟩ := Option.bind_eq_some_iff.mp h
    unfold DeployCaller.dispatch at first
    obtain ⟨⟨lr,pc⟩,_,called⟩ := Option.bind_eq_some_iff.mp first
    exact (ih rest).trans (invoke_allow (lr:=lr) (pc:=pc) (j:=j) called)

def Access (a : Caller) (m : Process) : Prop :=
  ∀ (write : Bool) (p n : Nat), sp a-1696 ≤ p → p+n ≤ sp a+641 → allow m write p n = true

theorem Access.group {a : Caller} {m : Process} (h : Access a m)
    (write : Bool) (p n : Nat) (lo : sp a-1504 ≤ p) (hi : p+n ≤ sp a+641) :
    allow m write p n = true := h write p n (by omega) hi

theorem access {a : Caller} {s cache : Nat} (r : Space a s cache) (b : Stack) (prior : Process) :
    Access a (place s cache a b (extra a b prior)) := by
  intro write p n lo hi
  have room := r.room
  apply PlatformProcess.allowed (by omega)
  intro i small
  refine ⟨_,mapped r b prior (p+i) (by omega) (by omega),?_⟩
  cases write <;> simp [PlatformProcess.permit,IteratorMapping.writable,
    IteratorMapping.executable,IteratorMapping.readable]

theorem Access.same {a : Caller} {m t : Process} (h : Access a m)
    (same : allow t = allow m) : Access a t := by
  intro write p n lo hi
  rw [same]
  exact h write p n lo hi

#print axioms batch_allow
#print axioms access
#print axioms Access.group
#print axioms Access.same
end Fastpq.Security.DeployPadReturn
