import FastpqFundedRotations
import FastpqFundedSearch

/-! Indexed searches in `execution_effect/funded_paths.rs`. The outer
option records an invalid index or exhausted recursion budget. An exact
slot view gives a strict height bound from the stored byte, so neither
failure is possible on the root or any represented subtree. -/
namespace Fastpq.Security.FundedIndex
open FundedTree (Span Tree height)
open FundedArena (Arena Interval sentinel)
open FundedRotations (View span)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

/-- Called on a nonempty subtree. Return the index, as required by erase. -/
def minimum (a : Arena) : Nat → Nat → Option Nat
  | _,0 => none
  | i,k+1 => do
    let n ← a.nodes[i]?
    if n.left = sentinel then some i else minimum a n.left k

def first (a : Arena) (i : Nat) : Option (Option Span) :=
  if i = sentinel then some none else do
    let j ← minimum a i 256
    let n ← a.nodes[j]?
    return some (span n)

variable {a : Arena} {i : Nat} {t : Tree} {ids : List Nat}

theorem empty_iff (view : View a i t ids) : i = sentinel ↔ t = .nil := by
  cases view with
  | nil => simp
  | node idx => simp [idx]

theorem minimum_ok (view : View a i t ids) (live : i ≠ sentinel) (fuel : Nat)
    (enough : height t < fuel) :
    ∃ j n, minimum a i fuel = some j ∧ j ∈ ids ∧ a.nodes[j]? = some n ∧
      n.left = sentinel ∧ FundedTree.minimum t = some (span n) := by
  induction view generalizing fuel with
  | nil => contradiction
  | @node i n l x r ls rs idx read value cache nd vl vr il ir =>
    simp only [height] at enough
    cases fuel with
    | zero => omega
    | succ k =>
      by_cases empty : n.left = sentinel
      · refine ⟨i,n,?_,by simp,read,empty,?_⟩
        · simp [minimum,read,empty]
        · rw [(empty_iff vl).mp empty,value]
          rfl
      · obtain ⟨j,m,found,mem,atJ,left,low⟩ := il empty k (by omega)
        refine ⟨j,m,?_,List.mem_append_left _ mem,atJ,left,?_⟩
        · simp [minimum,read,empty,found]
        · rw [FundedTree.minimum,low]
          rfl

theorem first_eq (view : View a i t ids) :
    first a i = some (FundedSearch.first t) := by
  by_cases empty : i = sentinel
  · simp [first,empty,(empty_iff view).mp empty,FundedSearch.first,FundedTree.minimum]
  obtain ⟨j,n,hit,_,rd,_,low⟩ := minimum_ok view empty 256 (FundedRotations.fits view)
  simp [first,empty,hit,rd,FundedSearch.first,low]

def predLoop (a : Arena) (p : Nat) (inc : Bool) :
    Nat → Nat → Option Span → Option (Option Span)
  | 0,_,_ => none
  | k+1,i,found =>
    if i = sentinel then some found else do
      let n ← a.nodes[i]?
      if n.start.toNat < p ∨ inc = true ∧ n.start.toNat = p then
        predLoop a p inc k n.right (some (span n))
      else predLoop a p inc k n.left found

def succLoop (a : Arena) (p : Nat) : Nat → Nat → Option Span → Option (Option Span)
  | 0,_,_ => none
  | k+1,i,found =>
    if i = sentinel then some found else do
      let n ← a.nodes[i]?
      if p ≤ n.start.toNat then succLoop a p k n.left (some (span n))
      else succLoop a p k n.right found

def predecessor (a : Arena) (i p : Nat) (inc : Bool) := predLoop a p inc 256 i none
def successor (a : Arena) (i p : Nat) := succLoop a p 256 i none

theorem pred_reads (view : View a i t ids) (p : Nat) (inc : Bool) (fuel : Nat)
    (found : Option Span) (enough : height t < fuel) :
    predLoop a p inc fuel i found = some (FundedSearch.predLoop p inc t found) := by
  induction view generalizing fuel found with
  | nil => cases fuel <;> simp_all [height,predLoop,FundedSearch.predLoop]
  | @node i n l x r ls rs idx read value cache nd vl vr il ir =>
    subst x
    simp only [height] at enough
    cases fuel with
    | zero => omega
    | succ k =>
      by_cases hit : n.start.toNat < p ∨ inc = true ∧ n.start.toNat = p
      · simpa [predLoop,idx,read,FundedSearch.predLoop,span,hit] using
          ir k (some (span n)) (by omega)
      · simpa [predLoop,idx,read,FundedSearch.predLoop,span,hit] using
          il k found (by omega)

theorem succ_reads (view : View a i t ids) (p fuel : Nat) (found : Option Span)
    (enough : height t < fuel) :
    succLoop a p fuel i found = some (FundedSearch.succLoop p t found) := by
  induction view generalizing fuel found with
  | nil => cases fuel <;> simp_all [height,succLoop,FundedSearch.succLoop]
  | @node i n l x r ls rs idx read value cache nd vl vr il ir =>
    subst x
    simp only [height] at enough
    cases fuel with
    | zero => omega
    | succ k =>
      by_cases hit : p ≤ n.start.toNat
      · simpa [succLoop,idx,read,FundedSearch.succLoop,span,hit] using
          il k (some (span n)) (by omega)
      · simpa [succLoop,idx,read,FundedSearch.succLoop,span,hit] using
          ir k found (by omega)

theorem pred_eq (view : View a i t ids) (p : Nat) (inc : Bool) :
    predecessor a i p inc = some (FundedSearch.predecessor t p inc) :=
  pred_reads view p inc 256 none (FundedRotations.fits view)

theorem succ_eq (view : View a i t ids) (p : Nat) :
    successor a i p = some (FundedSearch.successor t p) :=
  succ_reads view p 256 none (FundedRotations.fits view)

open FundedIntervals (top)

/-- The inner option reports a full path space. Charge counts include the
two subsequent neighbour lookups on a successful allocation. -/
def candidate (a : Arena) (i b : Nat) : Option (Option (Nat × Nat)) := do
  let prev ← predecessor a i b true
  match prev.filter (fun x => decide (b ≤ x.hi)) with
  | none => return some (b,3)
  | some y =>
    if y.hi = top then
      let low ← first a i
      match low.filter (fun x => decide (x.lo = 0)) with
      | none => return some (0,4)
      | some z => return if z.hi = top then none else some (z.hi+1,4)
    else return some (y.hi+1,3)

theorem candidate_eq (view : View a i t ids) (b : Nat) :
    candidate a i b = some (FundedSearch.candidate t b) := by
  simp only [candidate,pred_eq view,first_eq view,FundedSearch.candidate,
    FundedSearch.covering,FundedSearch.initial,Option.bind_eq_bind,Option.bind_some]
  cases (FundedSearch.predecessor t b true).filter (fun x => decide (b ≤ x.hi)) with
  | none => rfl
  | some y =>
    by_cases wrap : y.hi = top
    · simp only [wrap,↓reduceIte]
      cases (FundedSearch.first t).filter (fun x => decide (x.lo = 0)) <;> rfl
    · simp [wrap]

theorem path_eq {tab} (view : View a i t ids) (cov : FundedTree.Covers t tab)
    (ok : FundedIntervals.Valid tab) (b : Nat) :
    candidate a i b = some (FundedIntervals.candidate tab b) := by
  rw [candidate_eq view,FundedSearch.candidate_eq cov ok]

end Fastpq.Security.FundedIndex
