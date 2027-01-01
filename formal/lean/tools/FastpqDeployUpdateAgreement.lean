import FastpqDeployUpdateDriver

/-! Relate the three physical returns to the projection that groups
the five copies. The physical process also holds the saved scalar and updated cursor. Their
borrowed inputs, import requests and entry into padding agree. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open ImportBinder (Bank)
open DeployService (Source Resident)
open DeployBind (Schedule imports)
open DeployArgs (expected blocks saves)
open DeployUpdate (Frame bridge chain startBank)
open PlatformProcess (bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 950000
noncomputable section

variable {s cache height : Nat} {a : Caller} {disk b : Stack} {sig k msg : Bytes} {m : Process}

/-- Project the argument blocks using the ABI for comparison. The
driver uses the bank that actually comes back from each callee. -/
def arguments (s : Nat) (a : Caller) (m : Process) : Option DeployArgs.Plan := do
  let code ← DeployUpdate.decode s m
  DeployArgs.run a s code.before code.calls

private theorem planAt {code : DeployUpdate.Code} (a : Caller)
    (e : DeployUpdate.decode s m = some code) :
    arguments s a m = DeployArgs.run a s code.before code.calls := by
  unfold arguments
  exact DeployUpdate.bindSome e rfl

theorem arguments_eq (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (h : Resident a s cache b m b) (room : PlatformBorrow.Regions a) :
    arguments s a m = some (expected a s) := by
  exact (planAt a (DeployUpdate.decoded img src.ok h)).trans (DeployArgs.executed img.layout.fits room)

/-- The normalized comparison reads all the inputs before the copies.
The physical execution reloads the next input only after each return. -/
def observations (s : Nat) (a : Caller) (m : Process) (stack : Stack) (reg : Nat → Bank) := do
  let p ← arguments s a m
  let (r,k,msg) ← DeployArgs.load m p
  let qs ← DeployBind.callsSeen stack r k msg
  let jobs ← DeployArgs.jobs a reg p qs
  guard (qs.length = jobs.length)
  return (r,k,msg,qs.zip jobs)

def initial (a : Caller) (m : Process) (stack : Stack) :=
  PlatformCoherence.changeData m (store a 96 (get (ContextFrame.initial stack) 96 208))

structure Aligned (a : Caller) (s cache : Nat) (b : Stack) (m seeded : Process)
    (reg : Nat → Bank) (t : State) (r k msg : Bytes) (out ref : Process) (d : Stack) : Prop where
  observed : observations s a m t.mem reg = some (r,k,msg,imports.zip (PlatformTrace.jobs a reg))
  grouped : batch s (initial a m t.mem) ((imports.zip (PlatformTrace.jobs a reg)).take 5) = some ref
  returned : chain s a (initial a seeded t.mem) reg t.x ⟨saves,blocks⟩ =
    some ⟨out,sp a,{startBank a s (DeploySpill.bank t.x) with x30 := s+DeployReloc.entry+4*82}⟩
  frame : Frame a s cache b out d (r++k++msg)
  agree : bridge a out (sp a) (s+DeployReloc.entry+4*82) t =
    enter s a ref {t with mem := ContextFrame.initial t.mem} r k msg
  projected : enter s a ref {t with mem := ContextFrame.initial t.mem} r k msg =
    some (entry (sp a) s t.mem r k msg)

private theorem observe (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Resident a s cache b m b) (plan : arguments s a m = some (expected a s))
    (reg : Nat → Bank) (t : State) (sched : Schedule t.mem (sig.take 32) k msg s) :
    observations s a m t.mem reg =
      some (sig.take 32,k,msg,imports.zip (PlatformTrace.jobs a reg)) := by
  have n : imports.length = (PlatformTrace.jobs a reg).length := rfl
  unfold observations
  refine DeployUpdate.bindSome plan ?_
  refine DeployUpdate.bindSome (DeployArgs.loaded h borrow) ?_
  refine DeployUpdate.bindSome sched.seen ?_
  refine DeployUpdate.bindSome (DeployArgs.converted borrow reg s) ?_
  simp only [n,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

theorem aligned (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m b)
    (space : DeployPadReturn.Space a s cache) {seeded : Process} {data : Stack}
    (seed : Resident a s cache b seeded data) (acc : DeployPadReturn.Access a seeded)
    (coords : DeploySig.Key a b seeded)
    (sources : ∀ p, PlatformBorrow.Apart a p → get data p 32 = get b p 32)
    (scalar : get data (sp a) 32 = get b ((a.reg 1).toNat+32) 32)
    (reg : Nat → Bank) (t : State) (sched : Schedule t.mem (sig.take 32) k msg s) :
    ∃ out ref d, Aligned a s cache b m seeded reg t (sig.take 32) k msg out ref d := by
  have room := PlatformBorrow.regions borrow
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have plan := arguments_eq src img h room
  have observed := observe borrow h plan reg t sched
  have issued := (planAt a (DeployUpdate.decoded img src.ok h)).symm.trans plan
  have start := Frame.start src.clear seed acc coords sources scalar t.mem
  obtain ⟨out,d,ret,frame⟩ := DeployUpdate.through src img space borrow start sched reg t.x issued
  let bs := get (ContextFrame.initial t.mem) 96 208
  have width : bs.length = 208 := by simp [bs,WideStack.get]
  have old := DeployService.updated src.clear h (localStore a 96 bs (by omega))
  obtain ⟨ref,copied,current⟩ := initialCalls src old sched room reg
  have actual := (readBytes current 160 96 (by decide)).trans (firstBytes borrow bs width)
  have view := frame.view
  rw [show (sig.take 32 ++ k ++ msg).length = 96 by simp [len,key,size]] at view
  have ready := frame.acc false (sp a+96) 208 (by omega) (by omega)
  have agree := DeployUpdate.bridged img src.ok frame.live room t len key size ready view current actual
  exact ⟨out,ref,d,observed,copied,ret,frame,agree,entered img src.ok current room t len key size actual⟩

#print axioms arguments_eq
#print axioms aligned
end
end Fastpq.Security.DeployCaller
