import FastpqGuardMove
import FastpqGuardKeys

/-! Execute the control tree with byte memory. The data movement before
each call runs only on the branch that reaches it. A zero option tag
returns without reading any of the 160 payload bytes. -/
namespace Fastpq.Security.GuardTrace
open GuardBuffer (Effects Keeps localBytes unpack canonical tag)
open GuardBranch (CPU Result Flow Op update condition)
open GuardText (validate)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

abbrev Small := Stack → Nat → UInt32 → UInt32 → UInt32

def test (e : Effects) (small : Small) (sp : Nat) (s : Stack) :=
  let pair := e.comparisons (get s sp 160)
  small s (sp-736) pair.1 pair.2

/-- The call at word 5 writes the strict routine's 896-byte frame
back into the validator's stack before the diagnostic comparisons. -/
def strictBytes (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) :=
  GuardKeys.memory s sp bank (get s ptr 32)

theorem strict_kept (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) :
    Keeps sp s (strictBytes bank sp ptr s) := by
  intro i away
  exact GuardKeys.memory_outside _ _ _ _ i (by omega)

def blank : GuardBranch.Inputs := ⟨false,false,0,false,0⟩

def advance (e : Effects) (small : Small) (bank : GuardSave.Bank) (sp ptr : Nat)
    (s : Stack) (r : CPU) (op : Op) : Option (Stack × CPU) :=
  let go := fun t v => (update v r op).map fun a => (t,a)
  match op with
  | .bl 5 _ =>
    let g := GuardKeys.process s sp bank (get s ptr 32)
    go g.1 {blank with pass := g.2}
  | .tst => go s {blank with zero := GuardZero.run (get s ptr 32)}
  | .bl 31 _ => go (GuardMove.saved e sp ptr s).mem blank
  | .ldr => go s {blank with tag := tag sp s}
  | .bl 51 _ =>
    let t := GuardMove.move s sp
    go (localBytes e sp 51 t) {blank with canonical := GuardCanonical.run (get t ptr 32)}
  | .bl 54 _ => go (localBytes e sp 54 s) {blank with small := test e small sp s}
  | .bl .. => none
  | _ => go s blank

def eval (e : Effects) (small : Small) (bank : GuardSave.Bank) (sp ptr : Nat) : Flow → Stack → CPU → Option (Stack × Result)
  | .step op f, s, r => (advance e small bank sp ptr s r op).bind fun t => eval e small bank sp ptr f t.1 t.2
  | .branch testOp f g, s, r =>
    if condition r testOp then eval e small bank sp ptr f s r else eval e small bank sp ptr g s r
  | .ret, s, r => some (s,⟨r.x0,r.calls,GuardBranch.resume r.x0 == 16⟩)
  | .stuck, _, _ => none

def run (e : Effects) (small : Small) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) :=
  eval e small bank sp ptr (GuardBranch.decode validate 68 0) s {}

/-- Recover the final live bytes from the list of visited call sites. -/
def finish (e : Effects) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) (calls : List Nat) :=
  let t := strictBytes bank sp ptr s
  if calls = [5] then t else
  let d := unpack e sp ptr t
  if calls = [5,31] then d else
  let m := canonical e sp d
  if calls = [5,31,51] then m else localBytes e sp 54 m

theorem kept (e : Effects) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) (calls : List Nat) :
    Keeps sp s (finish e bank sp ptr s calls) := by
  have h := strict_kept bank sp ptr s
  have k := h.thenKept (GuardBuffer.footprint e sp ptr _)
  have l := k.thenKept (GuardBuffer.copied e sp _)
  unfold finish
  split
  · exact h
  split
  · exact k
  split
  · exact l
  · exact l.thenKept (GuardBuffer.scratch e sp 54 _)

def observe (e : Effects) (small : Small) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) :=
  let t := strictBytes bank sp ptr s
  let d := unpack e sp ptr t
  let c := GuardCopy.copy d sp e.vectors
  GuardBranch.run (GuardDecision.strict (get s ptr 32)) (GuardZero.run (get t ptr 32))
    (tag sp d) (GuardCanonical.run (get c ptr 32)) (test e small sp (localBytes e sp 51 c))

private theorem branch (x : Bool) : (x.toUInt64 % 2 == 0) = !x := by cases x <;> rfl

theorem trace (e : Effects) (small : Small) (bank : GuardSave.Bank) (sp ptr : Nat) (s : Stack) :
    run e small bank sp ptr s =
      some (finish e bank sp ptr s (observe e small bank sp ptr s).calls,observe e small bank sp ptr s) := by
  rw [run,GuardBranch.decoded]
  simp only [observe,GuardBranch.exact_run,GuardBranch.tree,eval,advance,update,condition,
    GuardKeys.process_eq,GuardKeys.agrees,GuardStrict.agrees,strictBytes,
    GuardMove.materialized,GuardMove.exact_move _ _ e.vectors,
    GuardText.strictEntry,GuardControl.decompress,GuardText.canonicalEntry,GuardControl.smallOrder,
    Nat.reduceEqDiff,↓reduceIte,Option.map_some,Option.bind_some,branch,
    List.nil_append,List.cons_append]
  generalize GuardDecision.strict _ = pass
  generalize GuardZero.run _ = z
  generalize tag _ _ = value
  generalize GuardCanonical.run _ = c
  generalize test _ _ _ _ = bit
  cases pass <;> cases z <;> cases c <;>
    by_cases isZero : value = 0 <;> by_cases low : bit = 0 <;>
    simp [isZero,low,GuardDecision.status,GuardBranch.path,finish,strictBytes,canonical] <;> decide +kernel

end Fastpq.Security.GuardTrace
