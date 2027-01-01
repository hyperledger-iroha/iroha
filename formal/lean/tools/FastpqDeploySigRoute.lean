import FastpqDeployGroupEntry
import FastpqDeployReturnJudge
import FastpqDeployReturnFetch

/-! Use the resident verifier text for the outer frame, nested group
frame, comparison and return. Only V52 can reach the nested frame.
The scalar refusal at V5814 needs neither the group nor the callback.
The fall-through takes the group frame, exit text and the submitted
signature from the process that supplied the group arguments. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open NoritoProof (Bytes)
open SignatureInput (Point)
open ContextLink (words)
open DeployReloc (entry)
open DeployService (Resident)
open DeployGroup (Output Preserved ValidOutput)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000

private def success (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64) (start : List Nat)
    (q : Output) : Option ReturnFrame.Exit := do
  let enter ← words q.mem (s+entry+4*245) 6
  let leave ← words q.mem (s+entry+4*2577) 6
  let tail ← words q.mem (s+entry+4*5791) 31
  let w ← DeployReturn.judge a q.mem q.restored (tail.take 23)
  let state ← ReturnFrame.execute start enter leave (tail.drop 24) a b t lr w
  return state.result

private def returned (last : Unit → Option (List Nat)) (a : Caller) (b t : Stack)
    (start : List Nat) (check : Option (Nat × Nat × Nat × Nat))
    (next : Unit → Option ReturnFrame.Exit) : Option ReturnFrame.Exit := do
  let branch ← check
  if branch.1 = 5814 then
    let tail ← last ()
    return ← ReturnFrame.early start ((tail.drop 23).take 1) (tail.drop 24) a b t
  guard (branch.1 = 52)
  next ()

private def resume (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64)
    (next : Process → Option Output) (start : List Nat) (mid : Process) :=
  returned (fun _ => words mid (s+entry+4*5791) 31) a b t start (gate mid (sp a) (s+entry+4*13))
    (fun _ => (next mid).bind (success s a b t lr start))

def route (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64)
    (m : Process) (next : Process → Option Output) : Option ReturnFrame.Exit := do
  let start ← words m (s+entry+4*0) 7
  let mid ← stage s a m
  resume s a b t lr next start mid

private def reference (body exitCode : Option (List Nat))
    (a : Caller) (b t : Stack) (lr : UInt64) (sig : Bytes) (start : List Nat)
    (check : Option (Nat × Nat × Nat × Nat)) (next : Unit → Option Point) :
    Option ReturnFrame.Exit := do
  let branch ← check
  let tail ← exitCode
  if branch.1 = 5814 then return ← ReturnMachine.close start tail a b t
  guard (branch.1 = 52)
  let main ← body
  let p ← next ()
  ReturnMachine.compare start main tail a b t lr sig p

private theorem agree (a : Caller) (b t : Stack) (lr : UInt64) (sig : Bytes)
    (code main tail : List Nat) {last : Unit → Option (List Nat)}
    {body finish : Option (List Nat)} {branch target : Option (Nat × Nat × Nat × Nat)}
    {next : Unit → Option ReturnFrame.Exit} {compute : Unit → Option Point}
    (bodyRef : body = some main) (tailRef : finish = some tail)
    (exitCode : last () = some tail) (same : branch = target)
    (go : next () = (compute ()).bind (ReturnMachine.compare code main tail a b t lr sig)) :
    returned last a b t (code.take 7) branch next =
      reference body finish a b t lr sig code target compute := by
  have fn : next = fun _ => (compute ()).bind (ReturnMachine.compare code main tail a b t lr sig) :=
    by funext u; cases u; exact go
  have thunk : last = fun _ => some tail := by funext u; cases u; exact exitCode
  rw [bodyRef,tailRef,thunk,same,fn]
  rfl

private theorem follow {lr : UInt64} {a : Caller} {s cache : Nat} {b : Stack} {sig : Bytes}
    {x : Option Output} {y : Option Point} {f : Output → Option ReturnFrame.Exit}
    {g : Point → Option ReturnFrame.Exit}
    (kept : Preserved a s cache b sig lr x) (go : x.map Output.point = y)
    (eq : ∀ q, ValidOutput a s cache b sig lr q → f q = g q.point) : x.bind f = y.bind g := by
  rw [← go]
  cases x with
  | none => rfl
  | some q => exact eq q (kept q rfl)

theorem success_eq {s cache height : Nat} {a : Caller} {b disk : Stack} {sig k msg : Bytes}
    (t : Stack) (lr : UInt64) (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (apart : (a.reg 1).toNat+32 ≤ sp a-64 ∨ sp a+576 ≤ (a.reg 1).toNat)
    (q : Output) (kept : ValidOutput a s cache b sig lr q) :
    success s a b t lr (ScalarLink.linked.take 7) q =
      ReturnMachine.compare ScalarLink.linked GroupText.text GroupText.exitCode a b t lr sig q.point := by
  obtain ⟨_,live⟩ := kept.live
  unfold success
  refine DeployWide.bindAt (DeployReturn.push img ok live) ?_
  refine DeployWide.bindAt (DeployReturn.pop img ok live) ?_
  refine DeployWide.bindAt (DeployGroup.returned img ok live) ?_
  simp only [ReturnMachine.compare,ReturnMachine.pieces.2.2.1,
    DeployReturn.judge_eq live borrow kept.acc kept.head apart kept.restored kept.xy kept.valid,Output.point]

private theorem starts {α β : Type} {x y : Option (List Nat)} {z : Option α}
    {w : List Nat} {mid : α} {f : List Nat → α → Option β} {g : List Nat → Option β}
    (first : x = some (w.take 7)) (second : z = some mid) (old : y = some w)
    (rest : f (w.take 7) mid = g w) :
    (x >>= fun code => z >>= f code) = (y >>= g) := by
  rw [first,second,old]
  exact rest

theorem route_eq {proc m mid : Process} {s cache height : Nat} {a : Caller} {sig k msg : Bytes}
    {next : Process → Option Output} {compute : Unit → Option Point}
    {b disk d : Stack} (t : Stack) (lr : UInt64)
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m b) (live : Resident a s cache b mid d)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (first : stage s a m = some mid)
    (branch : gate mid (sp a) (s+entry+4*13) = ScalarMachine.execute proc s a sig)
    (go : (next mid).map Output.point = compute () ∧ Preserved a s cache b sig lr (next mid)) :
    route s a b t lr m next = ReturnMachine.execute proc s a b t lr sig compute := by
  let f := resume s a b t lr next
  let g := fun code =>
    reference (words proc (s+GroupText.entry) 5546) (words proc (s+GroupLink.finish) 31)
      a b t lr sig code (ScalarMachine.execute proc s a sig) compute
  refine starts (f:=f) (g:=g) (DeployReturn.start img ok h) first (ReturnMachine.prologue mapped valid) ?_
  refine agree a b t lr sig ScalarLink.linked GroupText.text GroupText.exitCode
    (last:=fun _ => words mid (s+entry+4*5791) 31)
    (next:=fun _ => (next mid).bind (success s a b t lr (ScalarLink.linked.take 7)))
    (compute:=compute) (GroupLink.group mapped valid) (GroupLink.returned mapped valid)
    (DeployGroup.returned img ok live) branch ?_
  have sep := (DeployReturn.signatureRead img ok h borrow first).2.2
  exact follow go.2 go.1 (success_eq t lr img ok borrow (by omega))

#print axioms success_eq
#print axioms route_eq
end Fastpq.Security.DeploySig
