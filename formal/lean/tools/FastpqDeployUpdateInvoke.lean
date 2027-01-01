import FastpqDeployUpdateStep
import FastpqDeployUpdateRequests
import FastpqDeploySpillFrame

/-! Materialize the stack pairs produced by the prologue, run this
update's copies, publish its cursor and restore the four pairs from
the resulting process. The epilogue provides the next SP and link. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open ContextUpdate (Saved)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open DeploySpill (slots encode normalize resume)
open ImportBinder (Bank)
open DeployArgs (Args Op)
open DeployBind (Dispatch Schedule imports)
open DeployCaller (ran)
open DeployService (Source)
open PlatformExec (Job)
open PlatformProcess (allow bytes)
open DecoderRefinement (writeLE)
open DeployPadReturn (Space patch Access batch_allow)
set_option maxRecDepth 30000
set_option maxHeartbeats 1200000
noncomputable section

def invoke (a : Caller) (s : Nat) (reg : Nat → Bank) (i : Nat) (u : State)
    (ops : List Op) : Option State := do
  let t ← prepare s u ops (reg i)
  let jobs ← requests a reg t.args i t.calls
  let saved ← slots t.result
  let m ← DeployCaller.batch s (patch u.proc (u.base-64) saved) jobs
  guard (allow m true (t.args.ctx+192) 8)
  let out := patch m (t.args.ctx+192) (writeLE 8 t.result.mem.used)
  guard (allow out false (u.base-64) 64)
  let done ← resume t.code t.result (get (bytes out) (u.base-64) 64)
  return ⟨out,u.base-192+done.sp,done.saved⟩

variable {a : Caller} {s cache height i : Nat} {m : Process} {disk b d stack : Stack}
    {reg : Nat → Bank} {ops : List Op} {r : Saved} {x : Args} {raw chunk sig k msg : Bytes}
    {xs : List (Dispatch × Job)}

def emitted (n : Nat) := if n = 0 then DeployBind.initial else DeployBind.later n

private theorem commit {t : Process} {cpu : ContextUpdate.CPU} (low : 464 ≤ sp a)
    (start : prepare s ⟨m,sp a,r⟩ ops (reg i) = some (ready x cpu raw))
    (req : requests a reg x i (emitted raw.length) = some xs)
    (stop : Stopped cpu {r with x30 := x.link} (ContextUpdate.applied (memory raw) chunk) raw.length)
    (calls : DeployCaller.batch s (patch m (sp a-64) (encode {r with x30 := x.link})) xs = some t)
    (ctx : x.ctx = sp a+96) (perm : Access a t)
    (readback : get (bytes (patch t (sp a+288) (writeLE 8 (raw.length+32)))) (sp a-64) 64 =
      encode {r with x30 := x.link}) :
    invoke a s reg i ⟨m,sp a,r⟩ ops =
      some ⟨patch t (sp a+288) (writeLE 8 (raw.length+32)),sp a,normalize {r with x30 := x.link}⟩ := by
  have addr : x.ctx+192 = sp a+288 := by omega
  have wr := perm true (x.ctx+192) 8 (by omega) (by omega)
  have read := perm.same (DeployPadReturn.patch_allow t (sp a+288) (writeLE 8 (raw.length+32)))
  have rd := read false (sp a-64) 64 (by omega) (by omega)
  have used : cpu.mem.used = raw.length+32 := by rw [stop.mem]; rfl
  unfold invoke
  refine bindSome start ?_
  refine bindSome req ?_
  refine bindSome stop.slots ?_
  refine bindSome calls ?_
  refine bindSome (guardBool wr) ?_
  dsimp only [ready]
  rw [used,addr]
  refine bindSome (guardBool rd) ?_
  rw [readback]
  refine bindSome (DeploySpill.resumed cpu _ stop.pc stop.sp) ?_
  rw [Nat.sub_add_cancel (show 192 ≤ sp a by omega)]
  rfl

theorem invoked (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (space : Space a s cache) (h : Frame a s cache b m d raw)
    (sched : Schedule stack (sig.take 32) k msg s) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (issue : issueAt s (sp a) r ops = some x)
    (target : x.target = s+DeployReloc.updateEntry) (ctx : x.ctx = sp a+96)
    (len : x.len = 32) (input : Input a b x.src chunk)
    (pos : raw.length = 0 ∨ raw.length = 32 ∨ raw.length = 64)
    (req : requests a reg x i (emitted raw.length) = some xs)
    (mem : ∀ v ∈ xs, v ∈ imports.zip (PlatformTrace.jobs a reg))
    (data : (xs.map Prod.snd).foldl PlatformExec.effect d =
      ImportMemory.copy d (sp a+160+raw.length) x.src 32) :
    ∃ t final, invoke a s reg i ⟨m,sp a,r⟩ ops = some ⟨t,sp a,normalize {r with x30 := x.link}⟩ ∧
      Frame a s cache b t final (raw++chunk) := by
  obtain ⟨cpu,start,stop⟩ := prepared img src.ok h space.low (reg i) issue target ctx len input pos
  have width := DeploySpill.width {r with x30 := x.link}
  have saved := DeploySpill.spilled space borrow h width
  obtain ⟨t,calls,out⟩ := ran src saved.live sched (PlatformBorrow.regions borrow) xs mem
  have perm := saved.acc.same (batch_allow calls)
  have kept := DeploySpill.readback src space borrow h sched width mem calls (raw.length+32)
  have key := DeploySpill.batchKey src saved.live sched (PlatformBorrow.regions borrow) mem calls saved.key
  rw [data] at out
  obtain ⟨final,live⟩ := saved.advance space out perm key input.apart input.data (by omega)
  exact ⟨_,final,commit space.low start req stop calls ctx perm kept,live⟩

#print axioms invoked
end
end Fastpq.Security.DeployUpdate
