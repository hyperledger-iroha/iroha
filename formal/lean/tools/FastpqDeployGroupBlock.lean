import FastpqDeployGroupLoads
import FastpqDeployGroupProducts

/-! Interleave the four checked input pairs with the arithmetic of each
canonical block. Only X12 through X15 supply the final mapped stores. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open GroupScan (Field Pair)
open GroupOps (State Op put read step)
open GroupBlocks (canonical)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

private abbrev Source := Bool → Bool → Option Pair

private def fetch (m : Process) (x r : Nat) : Source := fun right high =>
  let p := if right then r else x
  inputPair m (if high then p+16 else p)

/-- Only an LDP may consult a source. The register-only instructions
ignore the two field arguments of step. Reject a premature STP. -/
private def advance (src : Source) (s : State) : Op → Option State
  | .load d e right high => do
    let v ← src right high
    return put (put s d v.1) e v.2
  | .store .. => none
  | op => some (step GroupScan.zero GroupScan.zero s op)

private def operands (src : Source) : Option (Field × Field) := do
  let xlo ← src false false
  let rlo ← src true false
  let rhi ← src true true
  let xhi ← src false true
  return ((xlo,xhi),(rlo,rhi))

private def fromPairs (xlo rlo rhi xhi : Option Pair) : Source :=
  fun right high => if right then (if high then rhi else rlo) else (if high then xhi else xlo)

private theorem orderedPairs (xlo rlo rhi xhi : Option Pair) (regs : State) :
    let src := fromPairs xlo rlo rhi xhi
    (canonical.take 98).foldlM (advance src) regs =
      (operands src).map (fun v => (canonical.take 98).foldl (step v.1 v.2) regs) := by
  cases xlo
  · rfl
  cases rlo
  · rfl
  cases rhi
  · rfl
  cases xhi <;> rfl

private theorem ordered (src : Source) (regs : State) :
    (canonical.take 98).foldlM (advance src) regs =
      (operands src).map (fun v => (canonical.take 98).foldl (step v.1 v.2) regs) := by
  have h : src = fromPairs (src false false) (src true false) (src true true) (src false true) := by
    funext right high
    cases right <;> cases high <;> rfl
  rw [h]
  exact orderedPairs _ _ _ _ _

private def commit (m : Process) (dst : Nat) (s : State) : Option (Process × Field × State) :=
  let v := ((read s 12,read s 13),(read s 14,read s 15))
  (putField m dst v).map (fun out => (out,v,{s with out := v}))

private theorem commit_eq (m : Process) (dst : Nat) (s : State) (a b : Field) :
    commit m dst s =
      let v := ((read s 12,read s 13),(read s 14,read s 15))
      (putField m dst v).map (fun out => (out,v,(canonical.drop 98).foldl (step a b) s)) := by
  rw [Products.stores]
  rfl

/-- V2374–2473 or V2477–2576 after the three address instructions.
No process writes occur before the final two STPs. -/
def execBlock (m : Process) (x r dst : Nat) (regs : State) :
    Option (Process × Field × State) := do
  let before ← (canonical.take 98).foldlM (advance (fetch m x r)) regs
  commit m dst before

/-- Moving successful reads together preserves the entire result. A
missing input pair or a denied output store still yields none. -/
theorem execBlock_loadInputs (m : Process) (x r dst : Nat) (regs : State) :
    execBlock m x r dst regs = (loadInputs m x r).bind fun v =>
      let z := Products.block regs v.1 v.2
      (putField m dst z.1).map (fun t => (t,z.1,z.2)) := by
  unfold execBlock
  rw [ordered,show operands (fetch m x r) = loadInputs m x r from rfl]
  cases loadInputs m x r with
  | none => rfl
  | some v =>
    exact commit_eq m dst ((canonical.take 98).foldl (step v.1 v.2) regs) v.1 v.2

theorem execBlock_eq {m : Process} {x r : Nat} {a b : Field}
    (hx : getField m x = some a) (hr : getField m r = some b)
    (dst : Nat) (regs : State) :
    execBlock m x r dst regs =
      (putField m dst (Products.block regs a b).1).map
        (fun t => (t,(Products.block regs a b).1,(Products.block regs a b).2)) := by
  rw [execBlock_loadInputs,loadInputs_eq hx hr,Option.bind_some]

#print axioms execBlock_loadInputs
#print axioms execBlock_eq
end Fastpq.Security.DeployGroup
