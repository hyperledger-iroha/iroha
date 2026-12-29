import FastpqFundedCover
import FastpqFundedSize
import FastpqFundedCharge

/-! Tree execution with the charged lookups and interval-count check.
The input consists of distinct keys in producer order. Each next path
comes from the tree's searches, independently of the reference table.
A failed capacity check is distinct from a refused work counter. -/
namespace Fastpq.Security.FundedWalk
open NoritoProof (Bytes)
open FundedTree FundedMerge
open FundedIntervals (Table Valid distance)
open FundedCharge (Halt bill)
open FundedBalance (AVL)
set_option maxHeartbeats 1700000
set_option maxRecDepth 8192

def nextLive (t : Tree) (p : Nat) :=
  (items t).length - (before t p).isSome.toNat - (after t p).isSome.toNat + 1

/-- The outer option records failure of checked_add or the interval limit.
The exception carries the work counter written at the refusing lookup. -/
def attempt (t : Tree) (base count limit steps : Nat) :
    Option (Except Halt (Nat × Nat × Tree)) :=
  match FundedSearch.candidate t base with
  | none => some ((bill limit 2 steps).bind fun s => .error ⟨.full,s⟩)
  | some (p,cost) =>
    match bill limit (cost-2) steps with
    | .error e => some (.error e)
    | .ok paid =>
      if distance base p < count then
        match bill limit 2 paid with
        | .error e => some (.error e)
        | .ok final =>
          if nextLive t p ≤ count ∧ nextLive t p < 2^64
          then some (.ok (p,final,coalesce t p)) else none
      else some (.error ⟨.window,paid⟩)

structure State where
  tree : Tree
  path : Bytes → Option Nat
  steps : Nat

def empty : State := ⟨.nil,fun _ => none,0⟩

def record (s : State) (k : Bytes) (p total : Nat) (t : Tree) : State :=
  ⟨t,fun x => if x = k then some p else s.path x,total⟩

structure Models (s : State) (a : Table) : Prop where
  valid : Valid a
  avl : AVL s.tree
  covers : Covers s.tree a
  path : s.path = a.path
  steps : s.steps = a.steps

theorem initial : Models empty FundedIntervals.empty :=
  ⟨FundedIntervals.initial,FundedBalance.empty,FundedCover.empty,rfl,rfl⟩

def Agrees (s : State) (k : Bytes) (spent : Nat)
    (x : Option (Except Halt (Nat × Nat × Tree))) (y : Except Halt Table) : Prop :=
  match x,y with
  | some (.error e),.error f => e = f
  | some (.ok (p,z,t)),.ok a =>
    Models (record s k p z t) a ∧ (items t).length ≤ spent + 1 ∧
    ∀ j, j ≠ k → a.path j = s.path j
  | _,_ => False

variable {s : State} {a : Table} {k : Bytes} {spent count : Nat}

theorem capacity (m : Models s a) (pop : (items s.tree).length ≤ spent)
    (room : spent < count) (width : count < 2^64) {p} (free : a.raw p = none) :
    nextLive s.tree p ≤ count ∧ nextLive s.tree p < 2^64 := by
  have size := FundedSize.room m.covers m.valid free pop room
  rw [FundedSize.next_live m.covers m.valid free] at size
  exact ⟨size,Nat.lt_of_le_of_lt size width⟩

theorem step (m : Models s a) (fresh : a.path k = none) (pop : (items s.tree).length ≤ spent)
    (room : spent < count) (width : count < 2^64) (b : UInt32) (cap : Nat) :
    Agrees s k spent (attempt s.tree b.toNat count cap s.steps)
      (FundedCharge.attempt a k b count cap) := by
  simp only [attempt,FundedCharge.attempt,m.steps,FundedSearch.candidate_eq m.covers m.valid,
    fresh,Option.isSome_none,Bool.false_eq_true,↓reduceIte]
  cases choose : FundedIntervals.candidate a b.toNat with
  | none => cases bill cap 2 a.steps <;> exact rfl
  | some pair =>
    obtain ⟨p,n⟩ := pair
    obtain ⟨free,fit,_⟩ := FundedIntervals.first_free m.valid (Nat.le_of_lt_succ b.toNat_lt) choose
    dsimp only
    have guard := capacity m pop room width free
    cases h : bill cap (n-2) a.steps with
    | error e => exact rfl
    | ok paid =>
      by_cases window : distance b.toNat p < count
      · simp only [Except.bind,window,↓reduceIte]
        cases h' : bill cap 2 paid with
        | error e => exact rfl
        | ok final =>
          simp only [guard,and_self,↓reduceIte,Agrees]
          have cov := FundedCover.coalesced m.covers m.valid fresh free fit n
          have valid := FundedIntervals.inserted (charge := n) m.valid fresh free fit
          have more := FundedSize.growth m.covers m.valid free
          refine ⟨⟨?_,FundedUpdate.avl m.avl p,?_,?_,rfl⟩,by omega,fun j ne => ?_⟩
          · exact ⟨valid.inverse,valid.extent⟩
          · exact ⟨cov.ordered,cov.bounds,cov.start,cov.stop,cov.complete⟩
          · simp [record,FundedIntervals.insert,m.path]
          simp [FundedIntervals.insert,ne,m.path]
      · simp only [Except.bind,window,↓reduceIte,Agrees]

structure Failure where
  committed : State
  halt : Halt

def run (count cap : Nat) (s : State) : List Bytes → Option (Except Failure State)
  | [] => some (.ok s)
  | k :: ks =>
    match attempt s.tree (FundedLeaf.base k).toNat count cap s.steps with
    | none => none
    | some (.error e) => some (.error ⟨s,e⟩)
    | some (.ok (p,z,t)) => run count cap (record s k p z t) ks

def Matches (x : Option (Except Failure State)) (y : Except FundedCharge.Refusal Table) : Prop :=
  match x,y with
  | some (.error e),.error f => e.halt = f.halt ∧ Models e.committed f.committed
  | some (.ok u),.ok v => Models u v
  | _,_ => False

theorem simulated {keys : List Bytes} (m : Models s a) (unique : keys.Nodup)
    (new : ∀ x ∈ keys, a.path x = none) (pop : (items s.tree).length ≤ spent)
    (room : spent + keys.length ≤ count) (width : count < 2^64) (cap : Nat) :
    Matches (run count cap s keys) (FundedCharge.run count cap a keys) := by
  induction keys generalizing s a spent with
  | nil => exact m
  | cons x xs ih =>
    obtain ⟨absent,tail⟩ := List.nodup_cons.mp unique
    rw [List.length_cons] at room
    have agree := step m (new x (by simp)) pop (show spent < count by omega) width (FundedLeaf.base x) cap
    rw [run,FundedCharge.run]
    cases h : attempt s.tree (FundedLeaf.base x).toNat count cap s.steps with
    | none => rw [h] at agree; contradiction
    | some res =>
      cases res with
      | error e =>
        rw [h] at agree
        cases g : FundedCharge.attempt a x (FundedLeaf.base x) count cap with
        | error f => rw [g] at agree; exact ⟨agree,m⟩
        | ok z => rw [g] at agree; contradiction
      | ok result =>
        obtain ⟨p,z,t⟩ := result
        rw [h] at agree
        cases g : FundedCharge.attempt a x (FundedLeaf.base x) count cap with
        | error f => rw [g] at agree; contradiction
        | ok u =>
          rw [g] at agree
          obtain ⟨model,size,stable⟩ := agree
          refine ih (spent := spent+1) model tail (fun y hy => ?_) size (by omega)
          have ne : y ≠ x := fun eq => absent (eq ▸ hy)
          rw [stable y ne,m.path,new y (by simp [hy])]

theorem distinct (xs : List Bytes) : xs.eraseDups.Nodup := by
  match xs with
  | [] => simp
  | x :: ys =>
    rw [List.eraseDups_cons,List.nodup_cons]
    refine ⟨fun h => ?_,distinct _⟩
    have ne := (List.mem_filter.mp (List.mem_eraseDups.mp h)).2
    simp at ne
termination_by xs.length
decreasing_by
  simp only [List.length_cons]
  exact Nat.lt_succ_of_le (List.length_filter_le ..)

theorem all (rows : List Bytes) (cap : Nat)
    (width : (FundedDictionary.ordered rows).length < 2^64) :
    let keys := FundedDictionary.ordered rows
    Matches (run keys.length cap empty keys)
      (FundedCharge.run keys.length cap FundedIntervals.empty keys) :=
  simulated (spent := 0) initial (distinct _) (fun _ _ => rfl)
    (Nat.le_refl 0) (by simp [FundedDictionary.ordered]) width cap

theorem prepared {c x o} (ok : FundedStatement.prepare c x = some o)
    (width : (FundedDictionary.ordered (FundedStatement.keys c x)).length < 2^64) :
    let keys := FundedDictionary.ordered (FundedStatement.keys c x)
    ∃ s, run keys.length c.maxSteps empty keys = some (.ok s) ∧ Models s o.table := by
  obtain ⟨_,done⟩ := FundedCharge.prepared ok
  have agree := all _ c.maxSteps width
  dsimp only at agree ⊢
  rw [done] at agree
  cases h : run _ _ _ _ with
  | none => rw [h] at agree; contradiction
  | some r =>
    cases r with
    | error _ => rw [h] at agree; contradiction
    | ok s => rw [h] at agree; exact ⟨s,rfl,agree⟩

end Fastpq.Security.FundedWalk
