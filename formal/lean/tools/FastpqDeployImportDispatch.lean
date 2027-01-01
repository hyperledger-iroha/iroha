import FastpqDeployImportEffects

/-! Track X27 and X28 through the mapped direct BL, both unconditional
branch islands, the checked ADRP/LDR/BR stub and its prebound target.
The pointer comes from the current process's readable eight-byte slot. -/
namespace Fastpq.Security.DeployPreserve.Imports
open IteratorMapping (Process fetch)
open PlatformProcess (bytes allow)
open DeployService (words jump Resident Source)
open DeployBind (Dispatch Schedule imports)
open ScalarMachine (Caller)
open PlatformExec (Job)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 500000

/-- Return the pointer slot, integer destination of LDR and bank after
ADRP. ContextStubs.stub checks all three words including BR X16. -/
def stub (pc : Nat) (ws : List Nat) (r : Pair) : Option (Nat × Nat × Pair) := do
  let slot ← ContextStubs.stub pc ws
  let a ← ws[0]?
  let b ← ws[1]?
  let page := (pc/4096+a/2^29%4+4*(a/32%2^19))*4096
  return (slot,b%32,assign r (a%32) page)

private theorem shape {pc slot : Nat} {ws : List Nat} (ok : ContextStubs.stub pc ws = some slot) :
    ∃ a b, ws = [a,b,0xd61f0200] ∧ a%32 = 16 ∧ b%32 = 16 := by
  unfold ContextStubs.stub at ok
  split at ok
  next a b =>
    obtain ⟨_,adrp,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,ldr,_⟩ := Option.bind_eq_some_iff.mp rest
    unfold guard at adrp ldr
    split at adrp
    next valid =>
      split at ldr
      next reg => exact ⟨a,b,rfl,valid.1,by omega⟩
      next => contradiction
    next => contradiction
  next => contradiction

theorem stub_eq (pc : Nat) (ws : List Nat) (r : Pair) :
    stub pc ws r = (ContextStubs.stub pc ws).map (fun p => (p,16,r)) := by
  unfold stub
  cases h : ContextStubs.stub pc ws with
  | none => rfl
  | some slot =>
    obtain ⟨a,b,rfl,x,y⟩ := shape h
    simp only [Option.bind_eq_bind,Option.bind_some,List.getElem?_cons_zero,
      List.getElem?_cons_succ,x,y,Option.map_some]
    rfl

def via (m : Process) (pc : Nat) (r : Pair) : Option (Nat × Nat × Pair) := do
  let p ← jump m pc
  let q ← jump m p
  stub q (← words m q 3) r

theorem via_eq (m : Process) (pc : Nat) (r : Pair) :
    via m pc r = (DeployService.via m pc).map (fun p => (p,16,r)) := by
  unfold via DeployService.via
  cases jump m pc with
  | none => rfl
  | some p =>
    simp only [Option.bind_eq_bind,Option.bind_some]
    cases jump m p with
    | none => rfl
    | some q =>
      rw [Option.bind_some,Option.bind_some]
      cases words m q 3 with
      | none => rfl
      | some ws => exact stub_eq q ws r

def call (m : Process) (s : Nat) (q : Dispatch) (r : Pair) : Option ((Nat × Nat) × Pair) := do
  let pc := s+q.base+4*q.site
  let w ← fetch m pc
  guard (w/2^26 = 37)
  let (slot,d,t) ← via m (GuardControl.target pc w) (assign r 30 (pc+4))
  guard (allow m false slot 8)
  let dst := DecoderRefinement.little (get (bytes m) slot 8)
  return ((pc+4,dst),assign t d dst)

theorem call_eq (m : Process) (s : Nat) (q : Dispatch) (r : Pair) :
    call m s q r = (DeployService.call m s q).map (fun t => (t,r)) := by
  simp only [call,DeployService.call]
  cases fetch m (s+q.base+4*q.site) with
  | none => rfl
  | some w =>
    by_cases bl : w/2^26 = 37
    · simp only [Option.bind_eq_bind,Option.bind_some,guard,bl,↓reduceIte,Option.pure_def,via_eq]
      cases DeployService.via m (GuardControl.target (s+q.base+4*q.site) w) with
      | none => rfl
      | some slot =>
        by_cases ok : allow m false slot 8 = true <;>
          simp only [Option.map_some,Option.bind_some,ok,↓reduceIte] <;> rfl
    · simp only [Option.bind_eq_bind,Option.bind_some,guard,bl,↓reduceIte];rfl

def dispatch (s : Nat) (m : Process) (q : Dispatch) (j : Job) (r : Pair) :
    Option (Process × Pair) := do
  let ((lr,dst),t) ← call m s q r
  invoke m lr dst j t

theorem dispatch_eq (s : Nat) (m : Process) (q : Dispatch) (j : Job) (r : Pair) :
    dispatch s m q j r = (DeployCaller.dispatch s m q j).map (fun t => (t,r)) := by
  unfold dispatch DeployCaller.dispatch
  rw [call_eq]
  cases DeployService.call m s q with
  | none => rfl
  | some v => exact invoke_eq m v.1 v.2 j r

/-- Under the deployed source and schedule premises the actual slot
leads to the selected symbol in the shared cache. -/
theorem selected {disk b d stack : Stack} {a : Caller} {s cache : Nat} {m : Process}
    {x k msg : Bytes} {reg : Nat → ImportBinder.Bank} {q : Dispatch} {j : Job}
    (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack x k msg s) (pair : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg))
    (room : PlatformBorrow.Regions a) (r : Pair) :
    call m s q r = some ((q.link s,ImportLoader.entry cache (ImportCalls.symbol j.site)),r) ∧
    dispatch s m q j r = some (PlatformProcess.replace m (PlatformExec.effect (bytes m) j),r) := by
  have dest := DeployService.calledAt src h sched pair
  have member := (List.of_mem_zip pair).2
  have safe := PlatformTrace.safe reg room j member
  have access := PlatformLocal.accessible a reg j member
  have wr := PlatformAccess.grant h.stored true (p:=j.dst) (n:=j.len)
    (Nat.le_of_lt safe.2.1) access.dst
  have rd := fun hc => PlatformAccess.grant h.stored false (p:=j.src) (n:=j.len)
    (safe.2.2 hc).2.1 (access.src hc)
  rw [call_eq,dest,Option.map_some,dispatch_eq,DeployCaller.dispatch,dest]
  exact ⟨rfl,congrArg (Option.map (fun t => (t,r))) (DeployService.called h.host (q.link s) j safe wr rd)⟩

def batch (s : Nat) : Process → List (Dispatch × Job) → Pair → Option (Process × Pair)
  | m, [], r => some (m,r)
  | m, (q,j)::xs, r => do
    let (t,next) ← dispatch s m q j r
    batch s t xs next

theorem batch_eq (s : Nat) (m : Process) (xs : List (Dispatch × Job)) (r : Pair) :
    batch s m xs r = (DeployCaller.batch s m xs).map (fun t => (t,r)) := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    obtain ⟨q,j⟩ := x
    rw [batch,dispatch_eq,DeployCaller.batch]
    cases DeployCaller.dispatch s m q j with
    | none => rfl
    | some t => exact ih t

#print axioms stub_eq
#print axioms via_eq
#print axioms call_eq
#print axioms dispatch_eq
#print axioms selected
#print axioms batch_eq
end Fastpq.Security.DeployPreserve.Imports
