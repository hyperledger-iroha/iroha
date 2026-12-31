import FastpqDeployGroupCounterCode
import FastpqDeployGroupCounterDigit
import FastpqDeployGroupLastWindow

/-! Execute the lower-window control with the value of X19 and the
decoded SUB and CBNZ. Both digit lookups use the live counter. Keep
the last call separate so that its returned X19 decides the exit. -/
namespace Fastpq.Security.DeployGroup.Counter
open GroupBuild (Frame)
open GroupLookup (Stack)
open GroupWindows (applyCall reuse before after beginCalls)
open GroupText (text)
set_option maxRecDepth 28000
set_option maxHeartbeats 420000

/-- A certified span can be traversed without changing X19. Treat unknown
register effects as failures. BL and its callee are checked separately. -/
def intact (pc : Nat) : List Nat → Bool
  | [] => true
  | w::ws =>
    let ok := if normal pc then (destinations w).any fun ds => !(ds.contains 19) else true
    ok && intact (pc+1) ws

theorem intact_eq {ws : List Nat} (ok : code ws) : intact 0 ws = true := by
  suffices ∀ (vs : List Nat) (pc : Nat),
      (∀ j, vs[j]? = ws[pc+j]?) → intact pc vs = true by
    exact this ws 0 (by intro j;rw [Nat.zero_add])
  intro vs
  induction vs with
  | nil => exact fun _ _ => rfl
  | cons v vs ih =>
    intro pc atPc
    have tail := ih (pc+1) fun j => by
      rw [show pc+1+j=pc+(j+1) by omega,← atPc]
      rfl
    rw [intact,Bool.and_eq_true]
    refine ⟨?_,tail⟩
    split
    · next h =>
      have atWord : ws[pc]? = some v := (atPc 0).symm
      obtain ⟨ds,dest,free⟩ := preserved ok h atWord
      simp [dest,free]
    · rfl

def routes (ws : List Nat) : Prop :=
  calls (GroupDecode.scan 0 ws) =
    [(612,4775),(616,3099),(1082,3099),(1086,4775),(1089,3099),(1092,2338),(1096,3766)]
  deriving Decidable

theorem routes_eq {ws : List Nat} (ok : code ws) : routes ws := (edges ok).1

/-- Only X19 and the group index are carried as machine control state.
The point calculation up to the last call still uses limb stacks. -/
structure Cursor where
  frame : Frame
  x19 : Nat
  pc : Nat

/-- The fixed selection writes at group SP+64. The variable selection
then reads the resulting stack and writes at group SP+288. -/
def rows (ws later : List Nat) (t : Frame) (x19 : Nat) : Option Frame := do
  let a ← digit ws t.cells true x19
  let u := GroupLookup.store t.cells (GroupLookup.raw true later a)
  let b ← digit ws u false x19
  return ⟨GroupVariable.store u (GroupVariable.raw true u b)⟩

theorem rows_eq {ws : List Nat} (recoded : GroupRecode.Code ws) (later : List Nat) (t : Frame) {i : Nat} (hi : i < 63) :
    rows ws later t (4*i) = some (select later t i) := by
  simp only [rows,digit_code recoded _ _ hi,Option.bind_eq_bind,Option.bind_some,Option.pure_def,
    select,GroupWindows.variableRow,GroupRecode.loop,hi,decide_true]

def tick (ws later : List Nat) (table : Stack) (c : Cursor) : Option (Frame × Nat) := do
  guard (c.pc = 613)
  let dec ← ws[613]?
  let x := sub dec c.x19
  let t := before.foldl applyCall (reuse table c.frame)
  let f ← rows ws later t x
  return ((after.take 4).foldl applyCall f,x)

def turns (ws first later : List Nat) (table : Stack) : Nat → Option Cursor
  | 0 => do
    guard (code ws)
    guard (intact 0 ws)
    guard (routes ws)
    let mov ← ws[193]?
    let f := beginCalls.foldl applyCall (select first ⟨table⟩ 63)
    return ⟨f,start mov,613⟩
  | n+1 => do
    let c ← turns ws first later table n
    let z ← tick ws later table c
    let br ← ws[1097]?
    return ⟨applyCall z.1 .accumulate,z.2,branch br z.2⟩

def pending (ws first later : List Nat) (table : Stack) (n : Nat) : Option (Frame × Nat) := do
  let c ← turns ws first later table n
  tick ws later table c

def partialFrame (later : List Nat) (table : Stack) (prev : Frame) (i : Nat) : Frame :=
  let t := before.foldl applyCall (reuse table prev)
  (after.take 4).foldl applyCall (select later t i)

private theorem tick_eq {ws : List Nat} (ok : code ws) (recoded : GroupRecode.Code ws) (later : List Nat) (table : Stack) (prev : Frame)
    {i : Nat} (hi : i < 63) :
    tick ws later table ⟨prev,4*(i+1),613⟩ = some (partialFrame later table prev i,4*i) := by
  simp only [tick,guard,↓reduceIte,Option.bind_eq_bind,Option.bind_some,Option.pure_def,
    (sites ok).2.1,sub_eq hi,rows_eq recoded _ _ hi,partialFrame]

private theorem endFrame (f : Frame) :
    applyCall ((after.take 4).foldl applyCall f) .accumulate = after.foldl applyCall f := rfl

private theorem joinFrame (first later : List Nat) (table : Stack) (n : Nat) :
    applyCall (partialFrame later table
      (windows first later beginCalls before after table n) (62-n)) .accumulate =
      windows first later beginCalls before after table (n+1) := by
  rw [partialFrame,endFrame,windows]

/-- At entry to each of the 63 lower windows, the previous edge
selected G613. The first 62 iterations branch back. -/
theorem turns_eq {ws : List Nat} (ok : code ws) (recoded : GroupRecode.Code ws)
    (first later : List Nat) (table : Stack) {n : Nat} (hn : n ≤ 62) :
    turns ws first later table n =
      some ⟨windows first later beginCalls before after table n,4*(63-n),613⟩ := by
  induction n with
  | zero =>
    simp only [turns,guard,ok,intact_eq ok,routes_eq ok,↓reduceIte,Option.bind_eq_bind,Option.bind_some,
      Option.pure_def,(sites ok).1,start_eq,windows]
  | succ n ih =>
    have small : 62-n < 63 := by omega
    have ne : 62-n ≠ 0 := by omega
    have step := ih (by omega)
    rw [show 63-n = (62-n)+1 by omega] at step
    rw [turns,step]
    simp only [Option.bind_eq_bind,Option.bind_some,tick_eq ok recoded _ _ _ small,(sites ok).2.2,
      Option.pure_def,branch_eq small,ne,↓reduceIte,joinFrame,show 63-(n+1) = 62-n by omega]

theorem pending_eq (first later : List Nat) (table : Stack) :
    pending text first later table 62 = some (lastFrame first later table,0) := by
  rw [pending,turns_eq linked GroupRecode.sites first later table (by decide : 62 ≤ 62)]
  exact tick_eq linked GroupRecode.sites later table
    (windows first later beginCalls before after table 62) (i:=0) (by decide)

#print axioms intact_eq
#print axioms routes_eq
#print axioms rows_eq
#print axioms turns_eq
#print axioms pending_eq
end Fastpq.Security.DeployGroup.Counter
