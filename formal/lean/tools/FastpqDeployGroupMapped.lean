import FastpqDeployGroupTable
import FastpqDeployGroupHelperTrace
import FastpqDeploySigAffine

/-! Fetch the inline body and read both generator addresses in the
resident verifier process. Check the relocated words before replacing
their PC-relative fields for the instruction schedule. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open DeployService (Resident)
open GroupText (constants)
set_option maxRecDepth 30000
set_option maxHeartbeats 900000

def operands (ws : List Nat) : Bool :=
  ws.length == 5546 && fixes.all fun f => ws[f.1]? == some f.2.2

def fetchWith {α : Type} (m : Process) (s : Nat)
    (next : List Nat → List Nat → List Nat → Option α) : Option α := do
  let ws ← ContextLink.words m (s+DeployReloc.entry+4*245) 5546
  guard (operands ws)
  let first ← GroupLink.limbs m (GuardControl.address s entry ws 196 1)
  let later ← GroupLink.limbs m (GuardControl.address s entry ws 625 1)
  next (DeployReloc.normalize ws fixes) first later

/-- The point-only reference uses the same fetches and the same arithmetic. -/
def run (m : Process) (s : Nat) (args : AffineMachine.Args) : Option Products :=
  fetchWith m s fun ws first later =>
    evaluate ws first later (fun _ => 0) SignatureExit.scratch args.2.1 args.1 args.2.2

def runAt (a : Caller) (m : Process) (s : Nat) (lr : UInt64) (args : AffineMachine.Args) : Option Output :=
  fetchWith m s fun ws first later =>
    calculateAt a m lr ws first later (fun _ => 0) SignatureExit.scratch args.2.1 args.1 args.2.2

theorem run_valid {m : Process} {s : Nat} {args : AffineMachine.Args} {v : Products}
    (ok : run m s args = some v) : v.Valid := by
  unfold run fetchWith at ok
  refine valid_bind ok fun _ ok => ?_
  refine valid_bind ok fun _ ok => ?_
  refine valid_bind ok fun _ ok => ?_
  exact valid_bind ok fun _ => evaluate_valid

theorem mappedAt {α : Type} {x : Option α} {f : α → Option Products}
    {v : α} {out : Option SignatureInput.Point} (ok : x = some v)
    (next : (f v).map Products.point = out) :
    (x >>= f).map Products.point = out := by
  rw [ok]
  exact next

private theorem fields : operands text = true := by decide +kernel

variable {disk b d : Stack} {a : Caller} {s cache height : Nat} {m proc : Process}

theorem runAt_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (room : DeployPadReturn.Space a s cache)
    (acc : DeployPadReturn.Access a m) (h : Resident a s cache b m d)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ WideStack.sp a+641 ≤ (a.reg 1).toNat)
    (deep : 2560 ≤ a.sp) (lr : UInt64) (args : AffineMachine.Args) :
    Retrieved a s cache b m lr (runAt a m s lr args) (run m s args) := by
  unfold runAt run fetchWith
  rw [group img ok h]
  simp only [Option.bind_eq_bind,Option.bind_some,restored]
  refine Retrieved.bind fun _ => ?_
  refine Retrieved.bind fun _ => ?_
  exact Retrieved.bind fun _ => calculateAt_eq room acc h deep sep lr _ _ _ _ _ _ _

theorem run_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s) (args : AffineMachine.Args) :
    (run m s args).map Products.point = SignatureExit.group proc s args := by
  obtain ⟨left,right⟩ := addresses img.layout.page
  have loaded := generator img ok h
  unfold run fetchWith
  refine mappedAt (group img ok h) ?_
  have test : (guard (operands text) : Option Unit) = some () := by
    simp only [fields,guard,↓reduceIte,Option.pure_def]
  refine mappedAt test ?_
  refine mappedAt (show GroupLink.limbs m (GuardControl.address s entry text 196 1) = some constants by rw [left,loaded]) ?_
  refine mappedAt (show GroupLink.limbs m (GuardControl.address s entry text 625 1) = some constants by rw [right,loaded]) ?_
  rw [restored]
  exact evaluate_eq ref valid _ _ _ _ _

#print axioms runAt_eq
#print axioms run_valid
#print axioms run_eq
end Fastpq.Security.DeployGroup
