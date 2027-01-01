import FastpqDeployFlowFinish

/-! Take the scalar branch in the same process used for the prologue.
The early return bypasses the entire update and compression path. On
the other arm the register pair comes back with the group output. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack sp)
open ScalarMachine (Caller)
open SignatureInput (Point)
open NoritoProof (Bytes)
open ContextLink (words)
open DeployReloc (entry)
open DeployService (Resident)
open DeployGroup (Output)
set_option maxHeartbeats 1100000
set_option maxRecDepth 25000

abbrev Next := Process → Pair → Option (Output × Pair)
abbrev Branch := Nat × Nat × Nat × Nat
abbrev Exit := ReturnFrame.Exit × Pair

def select (a : Caller) (b t : Stack) (start : List Nat) (r : Pair)
    (last : Unit → Option (List Nat)) (branch : Option Branch) (go : Unit → Option Exit) :
    Option Exit := do
  let test ← branch
  if test.1 = 5814 then
    let tail ← last ()
    let out ← ReturnFrame.early start ((tail.drop 23).take 1) (tail.drop 24) a b t
    return (out,r)
  guard (test.1 = 52)
  go ()

def route (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64) (m : Process) (next : Next) :
    Option Exit := do
  let held ← verifier s m (pair a.reg)
  let start ← words m (s+entry+4*0) 7
  let mid ← DeploySig.stage s a m
  select a b t start held (fun _ => words mid (s+entry+4*5791) 31)
    (DeploySig.gate mid (sp a) (s+entry+4*13))
    (fun _ => (next mid held).bind (finish s a b t lr start))

private def reference (body endCode : Option (List Nat)) (a : Caller)
    (b t : Stack) (lr : UInt64) (sig : Bytes) (input : List Nat)
    (branch : Option Branch) (compute : Unit → Option Point) : Option ReturnFrame.Exit := do
  let test ← branch
  let tail ← endCode
  if test.1 = 5814 then return ← ReturnMachine.close input tail a b t
  guard (test.1 = 52)
  let main ← body
  let p ← compute ()
  ReturnMachine.compare input main tail a b t lr sig p

private theorem choice (a : Caller) (b t : Stack) (lr : UInt64) (sig : Bytes)
    (code main tail : List Nat) (r : Pair) {last : Unit → Option (List Nat)}
    {body endCode : Option (List Nat)} {branch target : Option Branch}
    {go : Unit → Option Exit} {compute : Unit → Option Point}
    (bodyRef : body = some main) (tailRef : endCode = some tail)
    (exitCode : last () = some tail) (same : branch = target)
    (ok : go () = ((compute ()).bind (ReturnMachine.compare code main tail a b t lr sig)).map
      (fun x => (x,r))) :
    select a b t (code.take 7) r last branch go =
      (reference body endCode a b t lr sig code target compute).map (fun x => (x,r)) := by
  have thunk : last = fun _ => some tail := by funext v; cases v; exact exitCode
  rw [bodyRef,tailRef,thunk,same]
  cases target with
  | none => rfl
  | some test =>
    by_cases early : test.1 = 5814
    · simp only [select,reference,Option.bind_eq_bind,Option.bind_some,early,↓reduceIte,
        Option.pure_def,ReturnMachine.close]
      cases ReturnFrame.early (code.take 7) ((tail.drop 23).take 1) (tail.drop 24) a b t <;> rfl
    · by_cases good : test.1 = 52
      · simp only [select,reference,Option.bind_eq_bind,Option.bind_some,good,
          guard,↓reduceIte,Option.pure_def]
        exact ok
      · simp only [select,reference,Option.bind_eq_bind,Option.bind_some,early,good,
          guard,↓reduceIte,Option.pure_def]
        rfl

private theorem openFrame {α : Type} {r : Pair} {x y : Option (List Nat)} {z : Option α}
    {w : List Nat} {mid : α} {f : List Nat → α → Option Exit} {g : List Nat → Option ReturnFrame.Exit}
    (first : x = some (w.take 7)) (second : z = some mid) (old : y = some w)
    (rest : f (w.take 7) mid = (g w).map (fun q => (q,r))) :
    (x >>= fun code => z >>= f code) = (y >>= g).map (fun q => (q,r)) := by
  rw [first,second,old]
  exact rest

theorem route_eq {proc m mid : Process} {s cache height : Nat} {a : Caller} {sig k msg : Bytes}
    {next : Next} {compute : Unit → Option Point}
    {b disk d : Stack} (t : Stack) (lr : UInt64)
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m b) (live : Resident a s cache b mid d)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (first : DeploySig.stage s a m = some mid)
    (branch : DeploySig.gate mid (sp a) (s+entry+4*13) = ScalarMachine.execute proc s a sig)
    (go : Agrees a s cache b sig lr (pair a.reg) (next mid (pair a.reg)) (compute ())) :
    route s a b t lr m next =
      (ReturnMachine.execute proc s a b t lr sig compute).map (fun x => (x,pair a.reg)) := by
  let r := pair a.reg
  let f := fun start (u : Process) => select a b t start r
    (fun _ => words u (s+entry+4*5791) 31) (DeploySig.gate u (sp a) (s+entry+4*13))
    (fun _ => (next u r).bind (finish s a b t lr start))
  let g := fun code => reference (words proc (s+GroupText.entry) 5546)
    (words proc (s+GroupLink.finish) 31) a b t lr sig code (ScalarMachine.execute proc s a sig) compute
  unfold route
  refine DeployWide.bindAt (verifier_eq img ok h r) ?_
  refine openFrame (f:=f) (g:=g) (r:=r) (DeployReturn.start img ok h) first
    (ReturnMachine.prologue mapped valid) ?_
  refine choice a b t lr sig ScalarLink.linked GroupText.text GroupText.exitCode r
    (last:=fun _ => words mid (s+entry+4*5791) 31)
    (go:=fun _ => (next mid r).bind (finish s a b t lr (ScalarLink.linked.take 7)))
    (compute:=compute) (GroupLink.group mapped valid) (GroupLink.returned mapped valid)
    (DeployGroup.returned img ok live) branch ?_
  have sep := (DeployReturn.signatureRead img ok h borrow first).2.2
  exact follows t lr img ok borrow (by omega) go

#print axioms route_eq
end Fastpq.Security.DeployFlow.ReturnPath
