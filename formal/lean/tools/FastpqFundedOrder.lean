import FastpqFundedDictionary
import FastpqFundedStart

/-! Allocation uses the sorted set of full byte keys. Transfer lookups run
in debit then credit order even when the credit key sorts first. Sorting
and deduplication are extensional here. This proof leaves chronology and
the mapping from Rust's physical sort indices to those lookups separate. -/
namespace Fastpq.Security.FundedOrder
open NoritoProof (Bytes)
open FundedDictionary (build locate ordered scan)
open FundedIntervals (Table empty place)
open FundedLeaf (base)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

private def strict (x y : Bytes) := x ≤ y ∧ x ≠ y

private theorem dedup (xs : List Bytes) (h : xs.Pairwise (· ≤ ·)) :
    xs.eraseDups.Pairwise strict := by
  match xs with
  | [] => simp
  | x :: ys =>
    obtain ⟨below, rest⟩ := List.pairwise_cons.mp h
    rw [List.eraseDups_cons, List.pairwise_cons]
    constructor
    · intro y mem
      obtain ⟨hy, ne⟩ := List.mem_filter.mp (List.mem_eraseDups.mp mem)
      exact ⟨below y hy, Ne.symm (by simpa using ne)⟩
    · exact dedup _ (rest.filter _)
termination_by xs.length
decreasing_by
  simp only [List.length_cons]
  exact Nat.lt_succ_of_le (List.length_filter_le ..)

private theorem sorted (xs : List Bytes) : (ordered xs).Pairwise strict := by
  apply dedup
  have sorted := List.pairwise_mergeSort (le := fun a b : Bytes => decide (a ≤ b))
    (by
      intro a b c h k
      exact decide_eq_true (Std.le_trans (of_decide_eq_true h) (of_decide_eq_true k)))
    (by
      intro a b
      simp only [Bool.or_eq_true, decide_eq_true_eq]
      exact Std.le_total) xs
  simpa only [decide_eq_true_eq] using sorted

private theorem le_head {x y : Bytes} {xs : List Bytes}
    (sorted : (x :: xs).Pairwise strict) (mem : y ∈ x :: xs) : x ≤ y := by
  rcases List.mem_cons.mp mem with rfl|hy
  · exact Std.le_refl _
  · exact ((List.pairwise_cons.mp sorted).1 y hy).1

private theorem equal {xs ys : List Bytes} (h : xs.Pairwise strict)
    (g : ys.Pairwise strict) (same : ∀ k, k ∈ xs ↔ k ∈ ys) : xs = ys := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => rfl
    | cons y ys => simpa using same y
  | cons x xs ih =>
    cases ys with
    | nil => simpa using same x
    | cons y ys =>
      have eq := Std.le_antisymm (le_head h ((same y).mpr (by simp)))
        (le_head g ((same x).mp (by simp)))
      subst y
      obtain ⟨sx,tx⟩ := List.pairwise_cons.mp h
      obtain ⟨sy,ty⟩ := List.pairwise_cons.mp g
      refine congrArg (x :: ·) (ih tx ty ?_)
      intro k
      by_cases e : k = x
      · subst k
        exact ⟨fun m => False.elim ((sx x m).2 rfl),fun m => False.elim ((sy x m).2 rfl)⟩
      · simpa [e] using same k

/-- Multiplicity and original order of all rows are irrelevant to the
allocation table, including failures at the key and work bounds. -/
theorem ordered_eq {xs ys : List Bytes} (same : ∀ k, k ∈ xs ↔ k ∈ ys) :
    ordered xs = ordered ys := by
  apply equal (sorted xs) (sorted ys)
  intro k
  simpa [ordered] using same k

theorem build_eq {xs ys : List Bytes} (cap limit : Nat) (same : ∀ k, k ∈ xs ↔ k ∈ ys) :
    build xs cap limit = build ys cap limit := by
  unfold build
  rw [ordered_eq same]

theorem permuted {xs ys : List Bytes} (cap limit : Nat) (p : xs.Perm ys) :
    build xs cap limit = build ys cap limit :=
  build_eq cap limit fun _ => p.mem_iff

private theorem forward {x y : Bytes} (le : x ≤ y) (ne : x ≠ y) :
    ordered [x,y] = [x,y] := by
  unfold ordered
  rw [List.mergeSort_of_pairwise (by simp [le])]
  simp [List.eraseDups_cons, Ne.symm ne]

def read (t : Table) (x y : Bytes) : Option (UInt32 × UInt32) := do
  let p ← locate t x
  let q ← locate t y
  return (p,q)

def choose (cap limit : Nat) (x y : Bytes) : Option (UInt32 × UInt32) :=
  (build [x,y] cap limit).bind fun t => read t x y

theorem singleton (cap limit : Nat) (x : Bytes) :
    (build [x] cap limit).bind (fun t => locate t x) =
      if 1 ≤ cap then FundedPair.single limit (base x) else none := by
  have one : ordered [x] = [x] := by simp [ordered, List.eraseDups_cons]
  rw [build, one, ← FundedStart.single_eq limit x]
  by_cases h : 1 ≤ cap
  · simp [h,scan,FundedStart.single,locate,Option.map_eq_bind,Function.comp_def]
  · simp [h]

theorem repeated (cap limit : Nat) (x : Bytes) :
    choose cap limit x x =
      if 1 ≤ cap then (FundedPair.single limit (base x)).map (fun p => (p,p))
      else none := by
  have same : build [x,x] cap limit = build [x] cap limit :=
    build_eq cap limit (by simp)
  have read_twice (t : Table) : read t x x = (locate t x).map (fun p => (p,p)) := by
    unfold read
    cases locate t x <;> rfl
  rw [choose,same]
  have lift : ((build [x] cap limit).bind (fun t => read t x x)) =
      ((build [x] cap limit).bind (fun t => locate t x)).map (fun p => (p,p)) := by
    cases build [x] cap limit with
    | none => rfl
    | some t => exact read_twice t
  rw [lift, singleton]
  split <;> rfl

theorem ascending (cap limit : Nat) (x y : Bytes) (le : x ≤ y) (ne : x ≠ y) :
    choose cap limit x y =
      if 2 ≤ cap then FundedPair.pair limit (base x) (base y) else none := by
  rw [choose,build,forward le ne,← FundedStart.pair_eq limit x y _ _ ne]
  by_cases h : 2 ≤ cap
  · simp [h,scan,FundedStart.pair,read,locate,Option.bind_assoc,Option.bind_map,Function.comp_def]
  · simp [h]

theorem swap (cap limit : Nat) (x y : Bytes) :
    choose cap limit x y = (choose cap limit y x).map Prod.swap := by
  rw [choose,choose,permuted cap limit (List.Perm.swap y x [])]
  cases build [y,x] cap limit with
  | none => rfl
  | some t =>
    change read t x y = (read t y x).map Prod.swap
    unfold read
    cases locate t x <;> cases locate t y <;> rfl

/-- The key cap counts distinct keys. For two distinct keys the smaller
full key gets the first slot, with the output restored to call order. -/
theorem choose_eq (cap limit : Nat) (x y : Bytes) :
    choose cap limit x y =
      if x = y then
        if 1 ≤ cap then (FundedPair.single limit (base x)).map (fun p => (p,p))
        else none
      else if 2 ≤ cap then
        if x ≤ y then FundedPair.pair limit (base x) (base y)
        else (FundedPair.pair limit (base y) (base x)).map Prod.swap
      else none := by
  by_cases e : x = y
  · subst y
    simpa only [↓reduceIte] using repeated cap limit x
  by_cases le : x ≤ y
  · simp [e,le,ascending cap limit x y le e]
  · have rev : y ≤ x := Or.resolve_left Std.le_total le
    rw [swap,ascending cap limit y x rev (Ne.symm e)]
    by_cases ok : 2 ≤ cap <;> simp [e,le,ok]

private theorem symmetric (a b : UInt32) : FundedPair.cost b a = FundedPair.cost a b := by
  by_cases h : a = b
  · subst b; rfl
  · simp [FundedPair.cost,h,Ne.symm h]

/-- Swapping the call order cannot affect either limit. -/
theorem limits (cap limit : Nat) (x y : Bytes) :
    (choose cap limit x y).isSome = true ↔
      if x = y then 1 ≤ cap ∧ 3 ≤ limit
      else 2 ≤ cap ∧ FundedPair.cost (base x) (base y) ≤ limit := by
  rw [choose_eq]
  by_cases e : x = y
  · by_cases one : 1 ≤ cap <;> simp [e,one,FundedPair.single_limits]
  by_cases two : 2 ≤ cap
  · by_cases le : x ≤ y
    · simp [e,two,le,FundedPair.limits]
    · simp [e,two,le,FundedPair.limits,symmetric (base x) (base y)]
  · simp [e,two]

end Fastpq.Security.FundedOrder
