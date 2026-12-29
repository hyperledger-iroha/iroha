import FastpqFundedIndexed
import FastpqFundedIndex
import FastpqFundedRuntime

/-! Execution on the prepaid array of indexed intervals. The root and
free head passed to each edit are the previous edit's outputs. Searches
are pure, so their charges can be collected in pairs. A refusal exposes
the failing counter and the state before the first edit.
TODO: relate these indexed operations to compiled pointer accesses,
allocation, cleanup and stack behaviour in the linked preparer. -/
namespace Fastpq.Security.FundedExecution
open NoritoProof (Bytes)
open FundedTree FundedMerge
open FundedArena (Arena)
open FundedStorage (Holds)
open FundedIndexed (Changed)
open FundedCharge (Halt bill)
open FundedIntervals (Table Valid distance)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def finish (a : Arena) (p : Nat) : Option Arena := do
  let pred ← FundedIndex.predecessor a a.root p false
  let succ ← FundedIndex.successor a a.root p
  let left := pred.filter fun x => decide (x.hi + 1 = p)
  let right := succ.filter fun x => decide (p + 1 = x.lo)
  let n := a.live - left.isSome.toNat - right.isSome.toNat + 1
  if n ≤ a.backing.capacity ∧ n < 2^64 then FundedIndexed.commit a p left right
  else none

def attempt (a : Arena) (base limit steps : Nat) :
    Option (Except Halt (Nat × Nat × Arena)) := do
  let choice ← FundedIndex.candidate a a.root base
  match choice with
  | none => some ((bill limit 2 steps).bind fun s => .error ⟨.full,s⟩)
  | some (p,cost) =>
    match bill limit (cost-2) steps with
    | .error e => some (.error e)
    | .ok paid =>
      if distance base p < a.backing.capacity then
        match bill limit 2 paid with
        | .error e => some (.error e)
        | .ok total => (finish a p).map fun b => .ok (p,total,b)
      else some (.error ⟨.window,paid⟩)

variable {a : Arena} {t : Tree} {tab : Table} {p : Nat}

theorem finished (h : Holds a t) (cov : Covers t tab) (ok : Valid tab)
    (free : tab.raw p = none) (fit : p ≤ FundedIntervals.top)
    (guard : FundedWalk.nextLive t p ≤ a.backing.capacity ∧ FundedWalk.nextLive t p < 2^64) :
    ∃ b, finish a p = some b ∧ Changed a b (coalesce t p) := by
  obtain ⟨_,_,_,view⟩ := h.stored
  have size := FundedSize.next_live cov ok free
  obtain ⟨b,run,change⟩ := FundedIndexed.committed h cov ok free fit (by rw [size];exact guard.1)
  refine ⟨b,?_,change⟩
  simp only [finish,FundedIndex.pred_eq view,FundedIndex.succ_eq view,
    Option.bind_eq_bind,Option.bind_some,h.live]
  change (if FundedWalk.nextLive t p ≤ a.backing.capacity ∧ FundedWalk.nextLive t p < 2^64
    then FundedIndexed.commit a p (before t p) (after t p) else none) = some b
  simp [guard,run]

def Refines (a : Arena) (actual : Option (Except Halt (Nat × Nat × Arena)))
    (spec : Option (Except Halt (Nat × Nat × Tree))) : Prop :=
  match spec with
  | none => actual = none
  | some (.error e) => actual = some (.error e)
  | some (.ok (p,z,u)) => ∃ b, actual = some (.ok (p,z,b)) ∧ Changed a b u

theorem step (h : Holds a t) (cov : Covers t tab) (ok : Valid tab)
    (b : UInt32) (cap steps : Nat) :
    Refines a (attempt a b.toNat cap steps)
      (FundedWalk.attempt t b.toNat a.backing.capacity cap steps) := by
  obtain ⟨_,_,_,view⟩ := h.stored
  simp only [attempt,FundedIndex.candidate_eq view,Option.bind_eq_bind,Option.bind_some,
    FundedWalk.attempt]
  cases choice : FundedSearch.candidate t b.toNat with
  | none => cases bill cap 2 steps <;> rfl
  | some pair =>
    obtain ⟨p,n⟩ := pair
    have eq := (FundedSearch.candidate_eq cov ok b.toNat).symm.trans choice
    obtain ⟨free,fit,_⟩ := FundedIntervals.first_free ok (Nat.le_of_lt_succ b.toNat_lt) eq
    dsimp only
    cases bill cap (n-2) steps with
    | error e => rfl
    | ok paid =>
      by_cases win : distance b.toNat p < a.backing.capacity
      · simp only [win,↓reduceIte]
        cases bill cap 2 paid with
        | error e => rfl
        | ok z =>
          dsimp only
          split
          · rename_i guard
            obtain ⟨u,run,ch⟩ := finished h cov ok free fit guard
            exact ⟨u,by rw [run];rfl,ch⟩
          · rename_i guard
            simp only [finish,FundedIndex.pred_eq view,FundedIndex.succ_eq view,
              Option.bind_eq_bind,Option.bind_some,h.live,Refines]
            unfold FundedWalk.nextLive before after at guard
            simp only [guard,↓reduceIte,Option.map_none]
      · simp [win,Refines]

end Fastpq.Security.FundedExecution
