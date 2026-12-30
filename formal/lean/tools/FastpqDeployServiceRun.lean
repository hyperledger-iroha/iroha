import FastpqDeployServiceStep
import FastpqDeployServiceBlock

/-! Run the deployed dispatch and platform instruction interpreters on
one process in program order. Relate the block read at the end to the
same verifier entry. For separately supplied process permissions the
first denied data access gives a refusal. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process)
open ImportMemory (Memory)
open ImportBinder (Bank)
open ImportLoader (entry)
open PlatformExec (Job)
open PlatformProcess (bytes allow replace)
open DeployBind (imports Schedule Dispatch)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open WideStack (sp)
set_option maxRecDepth 30000
set_option maxHeartbeats 1500000
noncomputable section

variable {s cache p : Nat} {a : Caller} {b disk stack d : Memory}
  {m : Process} {sig k msg r : Bytes} {reg : Nat → Bank}

def execute (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank)
    (stack : Memory) (r k msg : Bytes) : Option Process := do
  let qs ← DeployBind.callsSeen stack r k msg
  let js ← jobs a reg qs
  guard (qs.length = js.length)
  run s (sp a) m (qs.zip js)

theorem followed (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : PlatformBorrow.Regions a)
    (xs : List (Dispatch × Job))
    (mem : ∀ x ∈ xs, x ∈ imports.zip (PlatformTrace.jobs a reg)) :
    ∃ t, run s (sp a) m xs = some t ∧
      Resident a s cache b t ((xs.map Prod.snd).foldl (PlatformExec.applyJob (sp a)) d) := by
  induction xs generalizing m d with
  | nil => exact ⟨m,rfl,h⟩
  | cons x xs ih =>
    obtain ⟨q,j⟩ := x
    obtain ⟨t,first,live⟩ := advanced src h sched (mem _ (List.mem_cons_self ..)) room
    obtain ⟨u,rest,out⟩ := ih live (fun _ hx => mem _ (List.mem_cons_of_mem _ hx))
    exact ⟨u,by rw [run,first,Option.bind_some,rest],out⟩

def Faults : Prop :=
  ∀ {m : Process} {cache : Nat}, PlatformLink.Mapped m cache → ∀ lr j, PlatformExec.Safe j →
    let sym := ImportCalls.symbol j.site
    let bad := PlatformFaults.first m (PlatformLink.fetch m cache sym) (start (bytes m) lr j) 67
    (invoke m lr (entry cache sym) j =
      if bad.isSome then none else some (replace m (PlatformExec.effect (bytes m) j))) ∧
    (∀ f, bad = some f → allow m f.write f.address f.width = false)

theorem classified : Faults :=
  fun code lr j safe => ⟨faults code lr j safe,fun _ h => PlatformFaults.reason h⟩

structure Receipt (disk b : Memory) (a : Caller) (s cache : Nat) (sig k msg : Bytes)
    (reg : Nat → Bank) (prior t : Process) : Prop where
  executed : execute s a (place s cache a b prior) reg (ChallengeStack.view a b sig)
    (sig.take 32) k msg = some t
  retained : Resident a s cache b t (PlatformBorrow.output a b)
  links : ∀ q j, (q,j) ∈ imports.zip (PlatformTrace.jobs a reg) →
    q.link s = s+deployedBase j.site+4*(ImportCalls.index j.site+1) ∧ j.sp = ImportFrames.frame a j.site
  consumed : ∃ block state, PlatformMapped.readBlock a t = some block ∧
    block = SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg) ∧
    DeployHash.entered s a b = some (block,state) ∧
    ChallengeInputs.Receipt a b sig k msg block state

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

theorem receipt (src : Source disk b a s cache) (img : DeployConsumer.Image disk b p s)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (sched : Schedule (ChallengeStack.view a b sig) (sig.take 32) k msg s)
    (reg : Nat → Bank) (prior : Process) :
    ∃ t, Receipt disk b a s cache sig k msg reg prior t := by
  have start := placed src.whereAt src.clear b prior
  have js := observed a reg borrow.room sched
  rw [sched.seen,Option.bind_some] at js
  have aligned : imports.length = (PlatformTrace.jobs a reg).length := rfl
  obtain ⟨t,first,last⟩ := followed src start sched (PlatformBorrow.regions borrow)
    (imports.zip (PlatformTrace.jobs a reg)) (fun _ hx => hx)
  have all : (imports.zip (PlatformTrace.jobs a reg)).map Prod.snd = PlatformTrace.jobs a reg := rfl
  rw [all,PlatformTrace.effect] at last
  refine ⟨t,⟨?_,last,fun q j h => links a reg q j h s,block img src.ok borrow last.stored⟩⟩
  unfold execute
  refine chain sched.seen ?_
  refine chain js ?_
  have check : (guard (imports.length = (PlatformTrace.jobs a reg).length) : Option Unit) =
      some () := by simp only [guard,aligned,↓reduceIte]; rfl
  exact chain check first

#print axioms followed
#print axioms classified
#print axioms receipt
end
end Fastpq.Security.DeployService
