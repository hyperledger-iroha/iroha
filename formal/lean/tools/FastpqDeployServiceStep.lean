import FastpqDeployServiceVia
import FastpqDeployServiceBody
import FastpqDeployServiceJobs

/-! Fetch the deployed call, follow its branch islands and read the
destination from the process at this step. Use the link computed
from the fetched call's PC, including on zero-length copies. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process)
open ImportMemory (Memory)
open ImportLoader (entry binder)
open ImportCalls (symbol)
open PlatformProcess (bytes allow)
open PlatformExec (Job Safe)
open PlatformCoherence (changeData)
open DeployBind (Dispatch imports Schedule)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open WideStack (sp)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000
noncomputable section

def call (m : Process) (s : Nat) (q : Dispatch) : Option (Nat × Nat) := do
  let pc := s+q.base+4*q.site
  let w ← IteratorMapping.fetch m pc
  guard (w/2^26 = 37)
  let slot ← via m (GuardControl.target pc w)
  guard (allow m false slot 8)
  return (pc+4,DecoderRefinement.little (WideStack.get (bytes m) slot 8))

def step (s base : Nat) (m : Process) (q : Dispatch) (j : Job) : Option Process := do
  let t ← PlatformUnified.prepare m base j.site
  let (lr,dst) ← call t s q
  invoke t lr dst j

def run (s base : Nat) : Process → List (Dispatch × Job) → Option Process
  | m, [] => some m
  | m, (q,j)::rest => (step s base m q j).bind fun t => run s base t rest

variable {s cache : Nat} {a : Caller} {b d disk stack : Memory}
  {m : Process} {r k msg : Bytes} {q : Dispatch} {j : Job} {reg : Nat → ImportBinder.Bank}

structure Source (disk b : Memory) (a : Caller) (s cache : Nat) : Prop where
  ok : DeployBind.check DeployMach.fileSize disk = true
  whereAt : Locations s cache
  clear : Clear a s cache
  ready : DeployBind.Ready disk b s (binder cache) (entry cache .zero) (entry cache .copy)

private theorem pc_of_address
    (address : q.address =
      (match symbol j.site with | .zero => 0x117e8c288 | .copy => 0x117e8c4f0)) (cache : Nat) :
    q.pc (entry cache .zero) (entry cache .copy) = entry cache (symbol j.site) := by
  cases sym : symbol j.site <;> by_cases copy : q.target = DeployHash.copy <;>
    simp only [sym,Dispatch.address,Dispatch.pc,copy,↓reduceIte] at * <;> contradiction

theorem calledAt (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (pair : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) :
    call m s q = some (q.link s,entry cache (symbol j.site)) := by
  have l := src.whereAt
  have live := DeployBind.moved src.ok l.page l.fit src.ready h.same
  have member := (List.of_mem_zip pair).1
  obtain ⟨w,fetch,op,link,path,dst⟩ := DeployBind.dispatch src.ok l.page l.fit live.1 sched q member
  have word := fetched h fetch
  have ptr := via_eq h path
  have address := (pairs a reg q j pair).1
  have permit : allow m false (s+q.address) 8 = true := by
    rw [address]
    cases symbol j.site
    · exact (readable h l).1
    · exact (readable h l).2.1
  have value : DecoderRefinement.little (WideStack.get (bytes m) (s+q.address) 8) =
      entry cache (symbol j.site) := by
    rw [DeployBind.tail,path,pc_of_address address] at dst
    exact Option.some.inj dst
  simp only [call,word,op,ptr,permit,guard,Option.bind_eq_bind,Option.bind_some,
    Option.pure_def,↓reduceIte,value,link]

private theorem prepare (h : PlatformAccess.Stored a m d) (fit : sp a+512 < 2^64)
    (site : ImportCalls.Site) : PlatformUnified.prepare m (sp a) site =
      some (changeData m (fun v => PlatformExec.prepare (sp a) v site)) := by
  cases site
  all_goals try exact congrArg some (PlatformProcess.replace_bytes m).symm
  have rd := PlatformAccess.grant h false (p := sp a+96) (n := 208)
    (by omega) (fun _ _ => .inl (by omega))
  have dst := PlatformAccess.grant h true (p := sp a+304) (n := 208)
    (by omega) (fun _ _ => .inl (by omega))
  have len := PlatformAccess.grant h true (p := sp a+32) (n := 16)
    (by omega) (fun _ _ => .inl (by omega))
  simp only [PlatformUnified.prepare,rd,dst,len,Bool.and_self,↓reduceIte]

theorem advanced (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (pair : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg))
    (room : PlatformBorrow.Regions a) :
    ∃ t, step s (sp a) m q j = some t ∧
      Resident a s cache b t (PlatformExec.applyJob (sp a) d j) := by
  have member := (List.of_mem_zip pair).2
  have safe := PlatformTrace.safe reg room j member
  have access := PlatformLocal.accessible a reg j member
  have prior := updated src.clear h (PlatformLocal.prepared a j.site)
  have wr := PlatformAccess.grant prior.stored true (p:=j.dst) (n:=j.len)
    (Nat.le_of_lt safe.2.1) access.dst
  have rd := fun hc => PlatformAccess.grant prior.stored false (p:=j.src) (n:=j.len)
    (safe.2.2 hc).2.1 (access.src hc)
  have dest := calledAt src prior sched pair
  have next := called prior.host (q.link s) j safe wr rd
  refine ⟨_,?_,updated src.clear prior (PlatformLocal.effect access)⟩
  rw [step,prepare h.stored room.frame,Option.bind_eq_bind,Option.bind_some,dest]
  exact next

#print axioms calledAt
#print axioms advanced
end
end Fastpq.Security.DeployService
