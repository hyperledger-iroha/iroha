import FastpqDeployFlowWords
import FastpqDeployFlowJump
import FastpqDeployDalekLoop

/-! At each iteration, fetch and execute the arithmetic and SUBS, then
fetch B.NE. Only its actual destination selects exit or repetition.
Exhaustion of the evaluator's fuel is a separate failure. -/
namespace Fastpq.Security.DeployFlow
open DeployDalekMachine (State half size)
open DeployDalekCalls (noneLeft before body repeatBody)
open DeployMapped (Placement)
open DeployFile (Ready)
open WideStack (Stack)
set_option maxRecDepth 22000
set_option maxHeartbeats 600000

def walk (m : Stack) (slide : Nat) : Nat → State → Option State
  | 0,_ => none
  | fuel+1,s =>
    let t := chunk m slide noneLeft .powLast 5 79 s
    let pc := jump m slide (addr slide .powLast 84) t
    if pc = some (addr slide .powLast 85) then some t
    else if pc = some (addr slide .powLast 5) then walk m slide fuel t
    else none

def squareLoop (m : Stack) (slide : Nat) (n : Nat) (s : State) :=
  let initial := s.check (n != 0 && n ≤ 100)
  if n = 0 then initial
  else (walk m slide n initial).getD (s.check false)

def squares (m : Stack) (slide : Nat) (s : State) :=
  let t := chunk m slide noneLeft .powLast 0 5 s
  chunk m slide noneLeft .powLast 85 5 (squareLoop m slide (s.x 1%half) t)

variable {disk m : Stack} {slide sp : Nat}

/-- This also covers short test banks. A positive counter implies
that X1 exists, and the prefix leaves that slot in place. -/
theorem subtraction (s : State) (n : Nat) (cnt : s.x 1%half = n+1) :
    (body s).x 1%half = n ∧ (body s).z = (n == 0) := by
  obtain ⟨_,eq⟩ := DeployDalekLoop.preserved s
  rw [DeployDalekLoop.countdown]
  have k := (congrArg (·%half) eq).trans cnt
  generalize DeployDalekLoop.prefixState s = t at k ⊢
  have present : 1 < t.g.size := by
    apply Classical.byContradiction
    intro h
    simp only [State.x,State.raw,Nat.reduceEqDiff,↓reduceIte,
      Array.getElem?_eq_none (Nat.le_of_not_gt h),Option.getD_none,Nat.zero_mod] at k
  have small := Nat.mod_lt (t.x 1) (by decide : 0 < half)
  rw [k] at small
  have dec : (n+1+half-1)%half = n := by unfold half at *; omega
  have a : n < size := by unfold half at small; unfold size; omega
  have b : n < half := by omega
  simp only [DeployDalekLoop.subs,k,dec]
  simp only [State.put,State.base,State.x,State.raw,
    Nat.reduceEqDiff,↓reduceIte,Array.getElem?_setIfInBounds_self,present,Option.getD_some,
    Nat.mod_eq_of_lt a,Nat.mod_eq_of_lt b,true_and]
  simp

theorem taken (h : Ready disk slide m) (p : Placement sp slide) (s : State) (fuel : Nat) :
    walk m slide (fuel+1) s =
      if (body s).z = true then some (body s) else walk m slide fuel (body s) := by
  have atBody : chunk m slide noneLeft .powLast 5 79 = body :=
    (bottom slide).code_eq h p .powLast 5 79 (by decide)
  have apart : addr slide .powLast 5 ≠ addr slide .powLast 85 := by unfold addr; omega
  rw [walk,atBody,again h]
  cases (body s).z <;> simp only [apart,Option.some.injEq,Bool.false_eq_true,↓reduceIte]

theorem iterations (h : Ready disk slide m) (p : Placement sp slide) (s : State) (n fuel : Nat)
    (cnt : s.x 1%half = n+1) :
    walk m slide fuel s = if n+1 ≤ fuel then some (repeatBody (n+1) s) else none := by
  induction fuel generalizing n s with
  | zero => simp [walk]
  | succ fuel ih =>
    obtain ⟨cnt',z⟩ := subtraction s n cnt
    rw [taken h p,DeployDalekLoop.unroll s n z,z]
    cases n with
    | zero => simp [repeatBody]
    | succ n =>
      rw [ih (body s) n cnt']
      simp

theorem squareLoop_eq (h : Ready disk slide m) (p : Placement sp slide) (s : State) (n : Nat)
    (cnt : s.x 1%half = n) :
    squareLoop m slide n s = repeatBody n (s.check (n != 0 && n ≤ 100)) := by
  cases n with
  | zero => rfl
  | succ n =>
    simp only [squareLoop,Nat.succ_ne_zero,↓reduceIte]
    rw [iterations h p _ n (n+1) (show (s.check _).x 1%half = n+1 from cnt)]
    simp

theorem squares_eq (h : Ready disk slide m) (p : Placement sp slide) :
    squares m slide = DeployDalekCalls.squares := by
  have start : chunk m slide noneLeft .powLast 0 5 = before :=
    (bottom slide).code_eq h p .powLast 0 5 (by decide)
  funext s
  have cnt := congrArg (·%half) (DeployDalekLoop.entered s).2
  rw [squares,start,squareLoop_eq h p _ _ cnt,(bottom slide).code_eq h p .powLast 85 5 (by decide)]
  rfl

#print axioms subtraction
#print axioms taken
#print axioms iterations
#print axioms squareLoop_eq
#print axioms squares_eq
end Fastpq.Security.DeployFlow
