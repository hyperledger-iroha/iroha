import FastpqDeployGroupHelperStage
import FastpqDeployGroupCounterLoop
import FastpqDeployGroupCounterReg

/-! End the lower-window loop with a mapped call to epadd. Carry its
memory across the inversion and the two products to the four reloads.
No extra hypothesis on the helper's initial scratch contents is needed. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open PlatformProcess (bytes)
open ReturnFrame (groupSP)
open DeployPadReturn (Access Space)
open DeployService (Resident)
open SignatureInput (Point)
open DeployReturn (saveInner)
open GroupText (text)
set_option maxRecDepth 30000
set_option maxHeartbeats 1700000

/-- Carry X19 from the window countdown through the mapped call and
use the returned register at G1097. Project the two inputs at the
final call. The inversion, products and reloads use one byte map.
The packed batches and reductions use grouped arithmetic semantics. -/
def completed (a : Caller) (m : Process) (lr : UInt64) (ws first later : List Nat)
    (table : GroupLookup.Stack) (regs : GroupOps.State) : Option Output := do
  guard (Helper.code ws)
  guard ((ws.drop 2126).take 206 = productWords)
  let saved ← saveInner a m (ReturnSave.inner a lr)
  let pending ← Counter.pending ws first later table 62
  let f := pending.1.cells
  let entry := GroupOps.put regs 19 pending.2
  let z ← Helper.point (groupSP a-192) saved entry (GroupWindows.loaded f) (GroupVariable.loaded f)
  let br ← ws[1097]?
  guard (Counter.branch br (z.2.r 19) = 1098)
  let t ← Helper.reciprocal ws (groupSP a) z.1
  readback a t regs

def calculateAt (a : Caller) (m : Process) (lr : UInt64) (ws first later : List Nat)
    (src : GroupLookup.Stack) (regs : GroupOps.State) (p : Point) (k t : Nat) : Option Output := do
  let table ← prepare ws src regs p k t
  let plan ← program ws
  guard (plan = (GroupWindows.beginCalls,GroupWindows.before,GroupWindows.after,63))
  completed a m lr ws first later table regs

variable {a : Caller} {s cache : Nat} {b d : Stack} {m u : Process} {lr : UInt64}
  {first later : List Nat} {src table : GroupLookup.Stack} {regs : GroupOps.State}
  {p : Point} {k t : Nat}

private theorem done_eq (room : Space a s cache) (acc : Access a m) (deep : 2560 ≤ a.sp)
    (prep : prepare text src regs p k t = some table) (first later : List Nat) (lr : UInt64) :
    ∃ u, Helper.Writes (groupSP a-192) m u ∧
      completed a m lr text first later table regs =
        finishAt a u lr text regs (Helper.output first later table) := by
  obtain ⟨saved,start,_,_,rights,_⟩ := DeployReturn.savedInner acc deep (ReturnSave.inner a lr)
  obtain ⟨pfit,qfit⟩ := lastFrameFits first later table
  obtain ⟨z,ran,w,read⟩ := Helper.point_eq (Helper.allowed room rights) pfit qfit (GroupOps.put regs 19 0)
  have last : z.2.r 19 = 0 := (Helper.point_x19 ran).trans rfl
  have exit : Counter.branch 0xb5ffc393 (z.2.r 19) = 1098 := by
    rw [last]
    rfl
  obtain ⟨_,wt,ready⟩ := Helper.handoff_eq (first:=first) (later:=later)
    room (rights.same w.perm) prep read
  obtain ⟨u,prior,saved'⟩ := Helper.unSave room acc start (w.trans wt)
  refine ⟨u,prior,?_⟩
  simp only [completed,finishAt,guard,Helper.linked,↓reduceIte,
    Option.bind_eq_bind,Option.pure_def,Option.bind_some,start,saved',Counter.pending_eq,
    ran,(Counter.sites Counter.linked).2.2,exit,ready]

theorem completed_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (prep : prepare text src regs p k t = some table) (first later : List Nat) (lr : UInt64) :
    Retrieved a s cache b m lr (completed a m lr text first later table regs)
      (products text regs (Helper.output first later table)) := by
  obtain ⟨u,w,go⟩ := done_eq room acc deep prep first later lr
  obtain ⟨⟨_,alive⟩,same⟩ := Helper.transport room live w sep
  have step := finishAt_eq (Helper.operands_eq prep first later) room (acc.same w.perm) alive deep sep lr
  rw [go]
  refine ⟨step.result,?_⟩
  intro q eq
  have post := step.effects q eq
  exact ⟨post.live,post.acc,post.head.trans same,post.restored,post.xy⟩

theorem calculateAt_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (lr : UInt64) (first later : List Nat) (src : GroupLookup.Stack) (regs : GroupOps.State)
    (p : Point) (k t : Nat) :
    Retrieved a s cache b m lr (calculateAt a m lr text first later src regs p k t)
      (evaluate text first later src regs p k t) := by
  cases prep : prepare text src regs p k t with
  | none =>
    simp only [calculateAt,evaluate,operandStack,prep,Option.bind_eq_bind,Option.bind_none]
    exact ⟨rfl,fun q h => by contradiction⟩
  | some table =>
    simp only [calculateAt,evaluate,Helper.operands_eq prep first later,prep,program_text,
      guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
    exact completed_eq room acc live deep sep prep first later lr

#print axioms completed_eq
#print axioms calculateAt_eq
end Fastpq.Security.DeployGroup
