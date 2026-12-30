import FastpqDeployArgsJobs

/-! Convert the calls observed in each short update into physical jobs.
The caller provides the input slice and starting bank index. Retain both
zero-length calls in the schedule, including their one-past pointers. -/
namespace Fastpq.Security.DeployUpdate
open ScalarMachine (Caller)
open WideStack (sp Stack)
open ImportBinder (Bank)
open ImportCalls (Site)
open PlatformExec (Job)
open PlatformBorrow (sigPtr keyPtr msgPtr)
open DeployBind (Dispatch imports initial later)
open DeployArgs (Args expected request)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def requests (a : Caller) (reg : Nat → Bank) (x : Args) (i : Nat) (qs : List Dispatch) :
    Option (List (Dispatch × Job)) :=
  (qs.zipIdx i).mapM fun (q,j) => do
    let site ← match q.site with
      | 27 => some Site.first
      | 64 => some Site.next
      | _ => none
    let job ← request a reg x j site q
    return (q,job)

private theorem one (a : Caller) (reg : Nat → Bank) (ctx src target link : Nat) :
    requests a reg ⟨ctx,src,32,target,link⟩ 0 initial = some (initial.zip
      [PlatformTrace.make a reg 0 .next (ctx+64) src 32]) := by rfl

private theorem two (a : Caller) (reg : Nat → Bank) (ctx src target link i n : Nat) :
    requests a reg ⟨ctx,src,32,target,link⟩ i (later n) = some ((later n).zip
      [PlatformTrace.make a reg i .first (ctx+(64+n)) src 32,
       PlatformTrace.make a reg (i+1) .next (ctx+64) ((src+32)%PlatformCPU.limit) 0]) := by
  simp +decide only [requests,later,List.zipIdx_cons,List.zipIdx_nil,List.mapM_cons,List.mapM_nil,
    List.zip_cons_cons,List.zip_nil_left,request,DeployService.deployedBase,ImportCalls.index,
    guard,↓reduceIte,Option.bind_eq_bind,Option.bind_some,Option.pure_def,Nat.add_zero]

theorem groups (a : Caller) (reg : Nat → Bank) (s : Nat) (len : (a.reg 3).toNat = 32) :
    let p := expected a s
    let xs := imports.zip (PlatformTrace.jobs a reg)
    requests a reg p.first 0 initial = some (xs.take 1) ∧
    requests a reg p.second 1 (later 32) = some ((xs.drop 1).take 2) ∧
    requests a reg p.third 3 (later 64) = some ((xs.drop 3).take 2) := by
  have ctx : sp a+96+64 = sp a+160 := by omega
  have dst (n : Nat) : sp a+96+(64+n) = sp a+160+n := by omega
  simp only [expected,len,one,two,dst,ctx]
  exact ⟨rfl,rfl,rfl⟩

theorem effect (a : Caller) (reg : Nat → Bank) (d : Stack) :
    let xs := imports.zip (PlatformTrace.jobs a reg)
    ((xs.take 1).map Prod.snd).foldl PlatformExec.effect d =
      ImportMemory.copy d (sp a+160+0) (sigPtr a) 32 ∧
    (((xs.drop 1).take 2).map Prod.snd).foldl PlatformExec.effect d =
      ImportMemory.copy d (sp a+160+32) (keyPtr a) 32 ∧
    (((xs.drop 3).take 2).map Prod.snd).foldl PlatformExec.effect d =
      ImportMemory.copy d (sp a+160+64) (msgPtr a) 32 :=
  ⟨rfl,rfl,rfl⟩

/-- Padding derives both addresses from its own frame. The two request
cases ignore the update argument. -/
def padding (a : Caller) (reg : Nat → Bank) : Option (List (Dispatch × Job)) := do
  let [clear,trailer] := DeployBind.finish | none
  let unused : Args := ⟨0,0,0,0,0⟩
  let first ← request a reg unused 5 .clear clear
  let last ← request a reg unused 6 .trailer trailer
  return [(clear,first),(trailer,last)]

theorem padding_eq (a : Caller) (reg : Nat → Bank) (low : 464 ≤ sp a) :
    padding a reg = some ((imports.zip (PlatformTrace.jobs a reg)).drop 5) := by
  have adjust (k : Nat) : sp a-464+(464+k) = sp a+k := by
    rw [← Nat.add_assoc,Nat.sub_add_cancel low]
  have raw : padding a reg = some (DeployBind.finish.zip
      [PlatformTrace.make a reg 5 .clear (sp a-464+(464+(368+97))) 0 15,
       PlatformTrace.make a reg 6 .trailer (sp a-464+(464+(368+112))) (sp a-464+(464+32)) 16]) := rfl
  rw [raw,adjust,adjust,adjust]
  rfl

#print axioms groups
#print axioms effect
#print axioms padding_eq
end Fastpq.Security.DeployUpdate
