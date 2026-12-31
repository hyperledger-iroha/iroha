import FastpqDeployBindDispatch
import FastpqPlatformTrace

/-! Match each deployed branch to its routine, instruction index and
target before converting the argument offsets to physical addresses.
Position selects the input buffer. A zero-byte copy can have a wrapped
source, and padding addresses are relative to the padding frame. -/
namespace Fastpq.Security.DeployService
open ImportBinder (Bank)
open ScalarMachine (Caller)
open PlatformExec (Job)
open DeployBind (Dispatch imports Schedule callsSeen)
open ImportCalls (Site index symbol)
open PlatformArguments (Triple)
open NoritoProof (Bytes)
open WideStack (Stack)
set_option maxHeartbeats 1000000
set_option maxRecDepth 24000
noncomputable section

def deployedBase : Site → Nat
  | .first | .next => DeployReloc.updateEntry
  | .clear | .trailer => DeployHash.padEntry

/-- The clear call has no source and takes its count in X1. Its unused
X2 is the 16-byte trailer length in the platform register model. -/
private def argument (q : Dispatch) (site : Site) : Option Triple := do
  guard (q.base = deployedBase site ∧ q.site = index site)
  match symbol site, q.src with
  | .zero, none =>
    guard (q.target = DeployHash.zero)
    return (q.dst,q.len,16)
  | .copy, some off =>
    guard (q.target = DeployHash.copy)
    return (q.dst,off,q.len)
  | _, _ => none

def jobs (a : Caller) (reg : Nat → Bank) (qs : List Dispatch) : Option (List Job) := do
  guard (qs.length = ImportSchedule.sites.length)
  let args ← (qs.zip ImportSchedule.sites).mapM fun x => argument x.1 x.2
  PlatformTrace.collect a reg (ImportSchedule.sites.map ImportSchedule.event) args

theorem converted (a : Caller) (reg : Nat → Bank) (room : 1344 ≤ a.sp) :
    jobs a reg imports = some (PlatformTrace.jobs a reg) := by
  have args : (imports.zip ImportSchedule.sites).mapM (fun x => argument x.1 x.2) =
      some PlatformArguments.rawArgs := by rfl
  rw [jobs,args]
  exact PlatformTrace.addresses reg room

theorem observed (a : Caller) (reg : Nat → Bank) (room : 1344 ≤ a.sp)
    {s : Stack} {r k msg : Bytes} {slide : Nat} (sched : Schedule s r k msg slide) :
    (callsSeen s r k msg).bind (jobs a reg) = some (PlatformTrace.jobs a reg) := by
  rw [sched.seen,Option.bind_some]
  exact converted a reg room

private theorem paired (a : Caller) (reg : Nat → Bank) (q : Dispatch) (j : Job)
    (mem : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) :
    q.address = (match symbol j.site with | .zero => 0x117e8c288 | .copy => 0x117e8c4f0) ∧
    q.site = index j.site ∧ q.len = j.len ∧ q.base = deployedBase j.site ∧
    j.sp = ImportFrames.frame a j.site := by
  simp only [imports,DeployBind.initial,DeployBind.later,DeployBind.finish,List.cons_append,
    List.nil_append,PlatformTrace.jobs,List.zip_cons_cons,List.zip_nil_left,List.mem_cons,
    List.not_mem_nil,or_false,Prod.mk.injEq] at mem
  rcases mem with ⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩ <;>
    exact ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem pairs (a : Caller) (reg : Nat → Bank) (q : Dispatch) (j : Job)
    (mem : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) :
    q.address = (match symbol j.site with | .zero => 0x117e8c288 | .copy => 0x117e8c4f0) ∧
    q.site = index j.site ∧ q.len = j.len := by
  obtain ⟨addr,site,len,_⟩ := paired a reg q j mem
  exact ⟨addr,site,len⟩

theorem links (a : Caller) (reg : Nat → Bank) (q : Dispatch) (j : Job)
    (mem : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) (slide : Nat) :
    q.link slide = slide + deployedBase j.site + 4*(index j.site+1) ∧
    j.sp = ImportFrames.frame a j.site := by
  obtain ⟨_,site,_,base,sp⟩ := paired a reg q j mem
  exact ⟨by rw [Dispatch.link,base,site],sp⟩

#print axioms converted
#print axioms observed
#print axioms pairs
#print axioms links
end
end Fastpq.Security.DeployService
