import FastpqDeployFlowFootprint

/-! Resume the point computation from its current mapped process and
the pair returned from compression. The comparison, frame restores,
and write footprint all use this process. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack sp)
open ScalarMachine (Caller)
open SignatureInput (Point)
open NoritoProof (Bytes)
open ContextLink (words)
open DeployReloc (entry)
open DeployService (Resident)
open DeployGroup (Output ValidOutput)
set_option maxHeartbeats 920000
set_option maxRecDepth 25000

def compare (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64) (start : List Nat)
    (q : Output) : Option ReturnFrame.Exit := do
  let enter ← words q.mem (s+entry+4*245) 6
  let leave ← words q.mem (s+entry+4*2577) 6
  let tail ← words q.mem (s+entry+4*5791) 31
  let w ← DeployReturn.judge a q.mem q.restored (tail.take 23)
  let state ← ReturnFrame.execute start enter leave (tail.drop 24) a b t lr w
  return state.result

def finish (s : Nat) (a : Caller) (b t : Stack) (lr : UInt64) (start : List Nat)
    (q : Output × Pair) : Option (ReturnFrame.Exit × Pair) := do
  let held ← verifier s q.1.mem q.2
  (compare s a b t lr start q.1).map (fun x => (x,held))

structure Agrees (a : Caller) (s cache : Nat) (b : Stack) (sig : Bytes) (lr : UInt64)
    (r : Pair) (next : Option (Output × Pair)) (compute : Option Point) : Prop where
  point : next.map (fun q => q.1.point) = compute
  result : ∀ q, next = some q → ValidOutput a s cache b sig lr q.1 ∧ q.2 = r

variable {disk b : Stack} {s cache height : Nat} {a : Caller} {sig k msg : Bytes}

theorem finish_eq (t : Stack) (lr : UInt64)
    (img : DeployConsumer.Image disk b height s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (apart : (a.reg 1).toNat+32 ≤ sp a-64 ∨ sp a+576 ≤ (a.reg 1).toNat)
    (q : Output × Pair) (kept : ValidOutput a s cache b sig lr q.1) :
    finish s a b t lr (ScalarLink.linked.take 7) q =
      (ReturnMachine.compare ScalarLink.linked GroupText.text GroupText.exitCode a b t lr sig
        q.1.point).map (fun x => (x,q.2)) := by
  obtain ⟨_,live⟩ := kept.live
  unfold finish
  refine DeployWide.bindAt (verifier_eq img ok live q.2) ?_
  refine congrArg (Option.map (fun x => (x,q.2))) ?_
  exact DeploySig.success_eq t lr img ok borrow apart q.1 kept

private theorem transport {α β γ : Type} {p : α → β} {f : α → Option (γ × Pair)}
    {g : β → Option γ} {r : Pair} {x : Option α} {y : Option β}
    (matchPoint : x.map p = y)
    (step : ∀ q, x = some q → f q = (g (p q)).map (fun z => (z,r))) :
    x.bind f = (y.bind g).map (fun z => (z,r)) := by
  rw [← matchPoint]
  cases x with
  | none => rfl
  | some q => exact step q rfl

theorem follows {r : Pair} {next : Option (Output × Pair)} {compute : Option Point}
    (t : Stack) (lr : UInt64)
    (img : DeployConsumer.Image disk b height s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (apart : (a.reg 1).toNat+32 ≤ sp a-64 ∨ sp a+576 ≤ (a.reg 1).toNat)
    (go : Agrees a s cache b sig lr r next compute) :
    next.bind (finish s a b t lr (ScalarLink.linked.take 7)) =
      (compute.bind (ReturnMachine.compare ScalarLink.linked GroupText.text GroupText.exitCode
        a b t lr sig)).map (fun x => (x,r)) := by
  refine transport go.point ?_
  intro q run
  obtain ⟨kept,held⟩ := go.result q run
  rw [finish_eq t lr img ok borrow apart q kept,held]

#print axioms finish_eq
#print axioms follows
end Fastpq.Security.DeployFlow.ReturnPath
