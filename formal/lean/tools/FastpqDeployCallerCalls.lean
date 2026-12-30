import FastpqDeployCallerMachine

/-! Run the five update imports and the two padding imports as separate
batches. Each dispatch reads its own branch, stub and target in the
current process. Only the imported function changes data here. The
caller is responsible for the context move, trailer and padding tag. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open ImportBinder (Bank)
open ImportMemory (Memory)
open DeployBind (Dispatch Schedule imports)
open DeployService (Source Resident)
open PlatformExec (Job effect)
open PlatformBorrow (Regions sigPtr keyPtr msgPtr)
open ScalarMachine (Caller)
open WideStack (sp)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000
noncomputable section

def dispatch (s : Nat) (m : Process) (q : Dispatch) (j : Job) : Option Process := do
  let (lr,dst) ← DeployService.call m s q
  DeployService.invoke m lr dst j

def batch (s : Nat) : Process → List (Dispatch × Job) → Option Process
  | m, [] => some m
  | m, (q,j)::rest => (dispatch s m q j).bind fun t => batch s t rest

variable {s cache : Nat} {a : Caller} {b d disk stack : Memory}
  {m : Process} {r k msg : Bytes} {reg : Nat → Bank}

private theorem delivered (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : Regions a) {q : Dispatch} {j : Job}
    (pair : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) :
    ∃ t, dispatch s m q j = some t ∧ Resident a s cache b t (effect d j) := by
  have member := (List.of_mem_zip pair).2
  have safe := PlatformTrace.safe reg room j member
  have access := PlatformLocal.accessible a reg j member
  have wr := PlatformAccess.grant h.stored true (p:=j.dst) (n:=j.len)
    (Nat.le_of_lt safe.2.1) access.dst
  have rd := fun hc => PlatformAccess.grant h.stored false (p:=j.src) (n:=j.len)
    (safe.2.2 hc).2.1 (access.src hc)
  refine ⟨_,?_,DeployService.updated src.clear h (PlatformLocal.effect access)⟩
  rw [dispatch,DeployService.calledAt src h sched pair]
  exact DeployService.called h.host (q.link s) j safe wr rd

theorem ran (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : Regions a) (xs : List (Dispatch × Job))
    (mem : ∀ x ∈ xs, x ∈ imports.zip (PlatformTrace.jobs a reg)) :
    ∃ t, batch s m xs = some t ∧
      Resident a s cache b t ((xs.map Prod.snd).foldl effect d) := by
  induction xs generalizing m d with
  | nil => exact ⟨m,rfl,h⟩
  | cons x xs ih =>
    obtain ⟨q,j⟩ := x
    obtain ⟨t,first,live⟩ := delivered src h sched room (mem _ (List.mem_cons_self ..))
    obtain ⟨u,rest,out⟩ := ih live (fun _ hx => mem _ (List.mem_cons_of_mem _ hx))
    exact ⟨u,by rw [batch,first,Option.bind_some,rest],out⟩

/-- Both zero-length calls still execute. Their copy loops return the
input memory even when the one-past source pointer wraps to zero. -/
theorem initialCalls (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : Regions a) (reg : Nat → Bank) :
    ∃ t, batch s m ((imports.zip (PlatformTrace.jobs a reg)).take 5) = some t ∧
      Resident a s cache b t
        (PlatformSequence.updates d (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)) := by
  exact ran (reg:=reg) src h sched room ((imports.zip (PlatformTrace.jobs a reg)).take 5)
    (fun _ mem => List.mem_of_mem_take mem)

theorem finalCalls (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : Regions a) (reg : Nat → Bank) :
    ∃ t, batch s m ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some t ∧
      Resident a s cache b t
        (ImportMemory.copy (ImportMemory.zero d (sp a+465) 15) (sp a+480) (sp a+32) 16) := by
  exact ran (reg:=reg) src h sched room ((imports.zip (PlatformTrace.jobs a reg)).drop 5)
    (fun _ mem => List.mem_of_mem_drop mem)

#print axioms ran
#print axioms initialCalls
#print axioms finalCalls
end
end Fastpq.Security.DeployCaller
