import FastpqDeployFlowBlock
import FastpqDeployFlowRoute
import FastpqDeployFlowIssuePair

/-! Feed the staged update calls into both physical SHA callees. The
group continuation consumes the returned process and returns the point
together with the pair loaded from the compression frame. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open GuardSave (Bank)
open NoritoProof (Bytes)
open SignatureInput (Point)
open DeployService (Source Resident)
open DeployBind (Dispatch imports)
open DeployGroup (Output Preserved)
open DeployCaller (Call State)
open DeployPreserve (Pad.run resume)
set_option maxHeartbeats 1450000
set_option maxRecDepth 27000
noncomputable section

abbrev Issued := (Process × Call × List (Dispatch × PlatformExec.Job)) × Pair

def packed (s : Nat) (a : Caller) (lr : UInt64) (z : DeployCompress.Result) :=
  (DeployCompress.groupFrom s a lr z).map (fun q => (q,(z.x27,z.x28)))

def absorb (s : Nat) (a : Caller) (lr : UInt64) (scratch other : Bank) (x : Issued) :
    Option (Output × Pair) := do
  let u ← DeployPreserve.Pad.run s a x.1.1 x.1.2.1 x.1.2.2 (file x.2 scratch)
  let z ← resume s u other
  packed s a lr z

def calls (s : Nat) (a : Caller) (lr : UInt64) (reg : Nat → ImportBinder.Bank)
    (t : State) (scratch other : Bank) : Next := fun mid r => do
  let p ← updates s mid r
  let x ← issuePair s a mid reg t p
  absorb s a lr scratch other x

variable {a : Caller} {s cache height : Nat} {disk b d : Stack}
    {sig k msg : Bytes} {m proc mid : Process}
    {r : Pair} {lr : UInt64} {compute : Option Point}

private theorem bind {α : Type} {x : Option α} {p : α} {f : α → Option (Output × Pair)}
    (step : x = some p) (ok : Agrees a s cache b sig lr r (f p) compute) :
    Agrees a s cache b sig lr r (x >>= f) compute := by
  rw [step]
  exact ok

private theorem pack {out : Option Output} {u : Pair}
    (step : out.map Output.point = compute) (keep : Preserved a s cache b sig lr out)
    (same : u = r) :
    Agrees a s cache b sig lr r (out.map (fun q => (q,u))) compute := by
  cases out with
  | none => exact ⟨step,fun _ h => by contradiction⟩
  | some q =>
    refine ⟨step,?_⟩
    intro z eq
    have : (q,u) = z := Option.some.inj eq
    rw [← this]
    exact ⟨keep q rfl,same⟩

theorem absorbs (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (room : DeployPadReturn.Space a s cache)
    (reg : Nat → ImportBinder.Bank) (t : State) (scratch other : Bank)
    (frame : DeployUpdate.Frame a s cache b m d (sig.take 32 ++ k ++ msg))
    (deep : 2560 ≤ a.sp) (space : DeploySig.Space a s cache)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (r : Pair) (lr : UInt64) :
    let x := ((m,DeployCaller.entry (sp a) s t.mem (sig.take 32) k msg,
      (imports.zip (PlatformTrace.jobs a reg)).drop 5),r)
    Agrees a s cache b sig lr r (absorb s a lr scratch other x) (DeployHash.compute proc s a b) := by
  have hr : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have hk : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have hm : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have sched := DeployBind.schedule t.mem _ _ _ hr hk hm s
  have sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat := by
    have := DeployPadReturn.signatureHelperOutside space borrow
    omega
  obtain ⟨u,_,z,pad,h,link,point,keep⟩ := DeployPreserve.through src img borrow frame.live
    room frame.acc sched reg t.mem (file r scratch) other frame deep lr space mapped valid sep
  have joined := samePoint src img valid borrow h link point
  have pair_eq : (z.x27,z.x28) = r := by
    rw [link.first,link.second]
    rfl
  dsimp only
  unfold absorb
  refine bind pad ?_
  refine bind link.step ?_
  exact pack joined keep pair_eq

theorem calls_eq {last : Process} {tmp : Stack} (src : Source disk b a s cache)
    (img : DeployConsumer.Image disk b height s) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (room : DeployPadReturn.Space a s cache) (live : Resident a s cache b mid tmp)
    (reg : Nat → ImportBinder.Bank) (t : State) (scratch other : Bank)
    (sent : issue s a mid reg t = some (last,DeployCaller.entry (sp a) s t.mem (sig.take 32) k msg,
      (imports.zip (PlatformTrace.jobs a reg)).drop 5))
    (frame : DeployUpdate.Frame a s cache b last d (sig.take 32 ++ k ++ msg))
    (deep : 2560 ≤ a.sp) (space : DeploySig.Space a s cache)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (r : Pair) (lr : UInt64) :
    Agrees a s cache b sig lr r (calls s a lr reg t scratch other mid r)
      (DeployHash.compute proc s a b) := by
  have pairStep := issuePair_eq s a mid reg t r
  rw [sent,Option.map_some] at pairStep
  unfold calls
  refine bind (updates_eq img src.ok live r) ?_
  refine bind pairStep ?_
  exact absorbs src img borrow room reg t scratch other frame deep space mapped valid r lr

#print axioms absorbs
#print axioms calls_eq
end
end Fastpq.Security.DeployFlow.ReturnPath
