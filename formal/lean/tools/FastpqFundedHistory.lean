import Fastpq.Security.EffectExecution

/-! Sequential checks in `execution_effect/funded_preparation.rs::chronology`.
A path identifies a complete key. Entry.asset identifies the complete
definition and incarnation. The first touch of each path supplies its
initial value. Connecting these values to an authenticated state is a
separate obligation. The arithmetic checks run at row construction. -/
namespace Fastpq.Security.FundedHistory
open QuantityWords (Units)
open EffectExecution (Row Entry State put applyEntry execute)
set_option maxHeartbeats 1350000
set_option maxRecDepth 8192

structure History where
  last : UInt32 → Option Units
  retired : Nat → Bool
  nonzero : Nat → Nat

def empty : History := ⟨fun _ => none,fun _ => false,fun _ => 0⟩

def positive (u : Units) : Bool := u.limbs.any fun d => d.val != 0

def weight (balance : Bool) (u : Option Units) : Nat :=
  if balance && u.any positive then 1 else 0

def gate (h : History) (e : Entry) : Option History :=
  if h.retired e.asset = false ∧ (e.kind = .retire → h.nonzero e.asset = 0) then
    some {h with retired := fun a => if a = e.asset then decide (e.kind = .retire)
      else h.retired a}
  else none

/-- Count only observed balances. Subtraction precedes the checked
increment, even if both old and new balances are nonzero. -/
def observe (h : History) (a : Nat) (balance : Bool) (r : Row) : Option History :=
  let previous := h.last r.path
  let old := weight balance previous
  let new := weight balance (some r.afterValue)
  let next := h.nonzero a - old + new
  if (previous = none ∨ previous = some r.before) ∧ old ≤ h.nonzero a ∧
      (new = 0 ∨ next < 2^64) then
    some { h with
      last := fun k => if k = r.path then some r.afterValue else h.last k
      nonzero := fun b => if b = a then next else h.nonzero b }
  else none

def firstBalance (e : Entry) := decide (e.kind ≠ .retire)
def secondBalance (e : Entry) := decide (e.kind = .transfer)

def accept (h : History) (e : Entry) : Option History := do
  let g ← gate h e
  let m ← observe g e.asset (firstBalance e) e.first
  observe m e.asset (secondBalance e) e.second

def run (h : History) : List Entry → Option History
  | [] => some h
  | e :: es => (accept h e).bind fun m => run m es

def chronology (es : List Entry) : Option History := run empty es

def touch (r : Row) (s : State) : State :=
  fun k => if k = r.path then r.before else s k

def initial : List Entry → State → State
  | [],s => s
  | e :: es,s => touch e.first (touch e.second (initial es s))

def finish (h : History) (s : State) : State := fun k => (h.last k).getD (s k)

variable {h g m u : History} {a : Nat} {balance : Bool} {r : Row} {e : Entry} {es : List Entry}

theorem gated (pass : gate h e = some g) :
    h.retired e.asset = false ∧ (e.kind = .retire → h.nonzero e.asset = 0) ∧
    g.last = h.last ∧ g.nonzero = h.nonzero ∧
    ∀ b, g.retired b = if b = e.asset then decide (e.kind = .retire) else h.retired b := by
  unfold gate at pass
  split at pass
  · next good =>
    cases pass
    exact ⟨good.1,good.2,rfl,rfl,fun _ => rfl⟩
  · contradiction

theorem observed (pass : observe h a balance r = some u) :
    (h.last r.path = none ∨ h.last r.path = some r.before) ∧
    u.last = (fun k => if k = r.path then some r.afterValue else h.last k) ∧
    u.retired = h.retired ∧
    (u.nonzero a + weight balance (h.last r.path) =
      h.nonzero a + weight balance (some r.afterValue)) ∧
    ∀ b, b ≠ a → u.nonzero b = h.nonzero b := by
  unfold observe at pass
  dsimp only at pass
  split at pass
  · next good =>
    cases pass
    refine ⟨good.1,rfl,rfl,?_,?_⟩
    · simp only [↓reduceIte]
      omega
    · intro b ne
      simp [ne]
  · contradiction

theorem legs (pass : accept h e = some u) :
    ∃ g m, gate h e = some g ∧ observe g e.asset (firstBalance e) e.first = some m ∧
      observe m e.asset (secondBalance e) e.second = some u := by
  simp only [accept,Option.bind_eq_bind,Option.bind_eq_some_iff] at pass
  obtain ⟨g,first,m,next,last⟩ := pass
  exact ⟨g,m,first,next,last⟩

theorem row (pass : observe h a balance r = some u) (s : State) :
    finish h (touch r s) r.path = r.before ∧
      put (finish h (touch r s)) r = finish u s := by
  obtain ⟨chain,last,_⟩ := observed pass
  constructor
  · rcases chain with old|old <;> simp [finish,touch,old]
  · funext k
    by_cases key : k = r.path <;> simp [put,finish,touch,last,key]

theorem pair (arithmetic : EffectExecution.check e = true)
    (pass : accept h e = some u) (s : State) :
    applyEntry (finish h (touch e.first (touch e.second s))) e = some (finish u s) := by
  obtain ⟨g,m,test,one,two⟩ := legs pass
  have same : finish h = finish g := by unfold finish; rw [(gated test).2.2.1]
  obtain ⟨pre,first⟩ := row one (touch e.second s)
  obtain ⟨mid,second⟩ := row two s
  simp only [same,applyEntry,arithmetic,pre,first,mid,second,↓reduceIte,and_self]

theorem execute_from (arithmetic : ∀ e ∈ es, EffectExecution.check e = true)
    (pass : run h es = some u) (fallback : State) :
    execute (finish h (initial es fallback)) es = some (finish u fallback) := by
  induction es generalizing h with
  | nil => cases pass; rfl
  | cons e es ih =>
    obtain ⟨m,good,rest⟩ := Option.bind_eq_some_iff.mp pass
    have head := pair (arithmetic e List.mem_cons_self) good (initial es fallback)
    simp only [initial,execute,List.foldlM_cons,head,Option.bind_eq_bind,Option.bind_some]
    exact ih (fun x mem => arithmetic x (List.mem_cons_of_mem e mem)) rest

/-- Every checked tape runs in order from the initial values recorded at
first touch. Unreferenced paths retain the supplied fallback. -/
theorem serial (arithmetic : ∀ e ∈ es, EffectExecution.check e = true)
    (pass : chronology es = some h) (fallback : State) :
    execute (initial es fallback) es = some (finish h fallback) :=
  execute_from arithmetic (h := empty) pass fallback

private theorem local_initial {l v : State} {k} (eq : l k = v k) (xs : List Entry) :
    initial xs l k = initial xs v k := by
  induction xs with
  | nil => exact eq
  | cons x xs ih => simp only [initial,touch,ih]

theorem first_touch {s t : State} (ok : execute s es = some t) : initial es s = s := by
  induction es generalizing s with
  | nil => rfl
  | cons x xs ih =>
    simp only [execute,List.foldlM_cons,Option.bind_eq_bind,Option.bind_eq_some_iff] at ok
    obtain ⟨mid,applied,tail⟩ := ok
    obtain ⟨_,first,second,rfl⟩ := EffectExecution.applied applied
    funext k
    by_cases ka : k = x.first.path
    · simp [initial,touch,ka,first]
    by_cases kb : k = x.second.path
    · subst k
      simp [put,ka] at second
      simp [initial,touch,ka,second]
    have away : put (put s x.first) x.second k = s k := by simp [put,ka,kb]
    simp only [initial,touch,ka,kb,↓reduceIte]
    rw [← local_initial away xs,ih tail,away]

/-- Execution from a supplied state is equivalent to first-touch agreement
once the arithmetic and chronological checks have passed. -/
theorem agreement (arithmetic : ∀ e ∈ es, EffectExecution.check e = true)
    (pass : chronology es = some h) (s : State) :
    execute s es = some (finish h s) ↔ initial es s = s := by
  refine ⟨first_touch,fun same => ?_⟩
  simpa only [same] using serial arithmetic pass s

theorem closed (pass : accept h e = some u) (tag : e.kind = .retire) :
    u.retired e.asset = true ∧ u.nonzero e.asset = 0 := by
  obtain ⟨g,m,test,one,two⟩ := legs pass
  obtain ⟨_,zero,_,count,mark⟩ := gated test
  obtain ⟨_,_,r₁,n₁,_⟩ := observed one
  obtain ⟨_,_,r₂,n₂,_⟩ := observed two
  simp [weight,firstBalance,secondBalance,tag] at n₁ n₂
  constructor
  · simp [r₂,r₁,mark,tag]
  · simpa [n₁,count,zero tag] using n₂

theorem untouched (pass : accept h e = some u) (mark : h.retired a = true) :
    e.asset ≠ a ∧ u.retired a = true ∧ u.nonzero a = h.nonzero a := by
  obtain ⟨g,m,test,one,two⟩ := legs pass
  obtain ⟨live,_,_,count,flags⟩ := gated test
  have ne : a ≠ e.asset := by rintro rfl; simp [live] at mark
  obtain ⟨_,_,r₁,_,n₁⟩ := observed one
  obtain ⟨_,_,r₂,_,n₂⟩ := observed two
  exact ⟨ne.symm,by simp [r₂,r₁,flags,ne,mark],by rw [n₂ a ne,n₁ a ne,count]⟩

theorem excluded (pass : run h es = some u) (mark : h.retired a = true) :
    u.retired a = true ∧ u.nonzero a = h.nonzero a ∧ ∀ next ∈ es, next.asset ≠ a := by
  induction es generalizing h with
  | nil => cases pass; exact ⟨mark,rfl,by simp⟩
  | cons x xs ih =>
    obtain ⟨m,good,rest⟩ := Option.bind_eq_some_iff.mp pass
    obtain ⟨ne,retired,same⟩ := untouched good mark
    obtain ⟨final,count,tail⟩ := ih rest retired
    exact ⟨final,count.trans same,by simpa [ne] using tail⟩

theorem split_run {xs ys : List Entry} (pass : run h (xs ++ ys) = some u) :
    ∃ m, run h xs = some m ∧ run m ys = some u := by
  induction xs generalizing h with
  | nil => exact ⟨h,rfl,pass⟩
  | cons x xs ih =>
    rw [List.cons_append,run] at pass
    obtain ⟨g,good,rest⟩ := Option.bind_eq_some_iff.mp pass
    obtain ⟨m,pre,post⟩ := ih rest
    exact ⟨m,by rw [run,good,Option.bind_some,pre],post⟩

theorem retirement {xs ys : List Entry}
    (pass : chronology (xs ++ e :: ys) = some h) (tag : e.kind = .retire) :
    h.retired e.asset = true ∧ h.nonzero e.asset = 0 ∧ ∀ next ∈ ys, next.asset ≠ e.asset := by
  obtain ⟨g,_,rest⟩ := split_run (h := empty) pass
  obtain ⟨m,good,tail⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨mark,zero⟩ := closed good tag
  obtain ⟨final,count,noMore⟩ := excluded tail mark
  exact ⟨final,count.trans zero,noMore⟩

/-- A balance path belongs to exactly one asset. Supply and lifecycle
paths have no balance owner. This predicate is used only for counting. -/
def Owned (owner : UInt32 → Option Nat) (e : Entry) : Prop :=
  owner e.first.path = (if firstBalance e then some e.asset else none) ∧
  owner e.second.path = (if secondBalance e then some e.asset else none)

def paths (es : List Entry) := es.flatMap fun x => [x.first.path,x.second.path]

def visible (owner : UInt32 → Option Nat) (a : Nat) (h : History) (k : UInt32) :=
  weight (decide (owner k = some a)) (h.last k)

def count (owner : UInt32 → Option Nat) (a : Nat) (h : History) : List UInt32 → Nat
  | [] => 0
  | k :: ks => visible owner a h k + count owner a h ks

variable {owner : UInt32 → Option Nat} {keys : List UInt32}

private theorem same_count (same : ∀ k ∈ keys, u.last k = h.last k) :
    count owner a u keys = count owner a h keys := by
  induction keys with
  | nil => rfl
  | cons k ks ih =>
    have tail := ih (fun j mem => same j (List.mem_cons_of_mem k mem))
    rw [count,count,tail,visible,visible,same k List.mem_cons_self]

private theorem change_count {k : UInt32} (nd : keys.Nodup) (here : k ∈ keys)
    (same : ∀ j, j ≠ k → u.last j = h.last j) :
    count owner a u keys + visible owner a h k =
      count owner a h keys + visible owner a u k := by
  induction keys with
  | nil => contradiction
  | cons p ps ih =>
    obtain ⟨no,rest⟩ := List.nodup_cons.mp nd
    rw [count,count]
    rcases List.mem_cons.mp here with eq | mem
    · subst p
      have eqTail : count owner a u ps = count owner a h ps :=
        same_count (fun j hj => same j (by rintro rfl; exact no hj))
      omega
    have first : visible owner a u p = visible owner a h p := by
      rw [visible,visible,same p (by rintro rfl; exact no mem)]
    have tail := ih rest mem
    omega

private theorem counted_row {b : Nat} (pass : observe h b balance r = some u)
    (own : owner r.path = (if balance then some b else none))
    (nd : keys.Nodup) (here : r.path ∈ keys)
    (before : h.nonzero a = count owner a h keys) :
    u.nonzero a = count owner a u keys := by
  obtain ⟨_,last,_,delta,other⟩ := observed pass
  have after : u.last r.path = some r.afterValue := by simp [last]
  have changed := change_count (owner := owner) (a := a) (u := u) (h := h) nd here
    (by intro k ne; simp [last,ne])
  unfold visible at changed
  rw [after] at changed
  by_cases eq : a = b
  · subst b
    have check : decide (owner r.path = some a) = balance := by cases balance <;> simp [own]
    rw [check] at changed
    omega
  · have check : decide (owner r.path = some a) = false := by
      cases balance <;> simp [own,Ne.symm eq]
    simp [check,weight] at changed
    exact (other a eq).trans (before.trans changed.symm)

private theorem counted_run (pass : run h es = some u)
    (owned : ∀ x ∈ es, Owned owner x) (nd : keys.Nodup) (all : paths es ⊆ keys)
    (before : h.nonzero a = count owner a h keys) : u.nonzero a = count owner a u keys := by
  induction es generalizing h with
  | nil => cases pass; exact before
  | cons x xs ih =>
    obtain ⟨g,good,tail⟩ := Option.bind_eq_some_iff.mp pass
    obtain ⟨test,mid,entry,one,two⟩ := legs good
    obtain ⟨_,_,last,total,_⟩ := gated entry
    have initialCount : test.nonzero a = count owner a test keys := by
      rw [total,before]
      exact same_count (fun _ _ => congrFun last.symm _)
    have pair := owned x List.mem_cons_self
    have first := counted_row one pair.1 nd (all (by simp [paths])) initialCount
    have second := counted_row two pair.2 nd (all (by simp [paths])) first
    exact ih tail (fun y hy => owned y (List.mem_cons_of_mem x hy))
      (fun _ hm => all (by simp [paths] at hm ⊢; exact Or.inr (Or.inr hm))) second

/-- Every occupied balance contributes once, even after repeated updates
to the same account or a self-transfer. The list may include untouched
paths, whose contribution is zero. -/
theorem census (pass : chronology es = some h) (owned : ∀ x ∈ es, Owned owner x)
    (nd : keys.Nodup) (all : paths es ⊆ keys) (a : Nat) :
    h.nonzero a = count owner a h keys := by
  apply counted_run (h := empty) pass owned nd all
  clear nd all
  induction keys with
  | nil => rfl
  | cons k ks ih => rw [count,← ih]; simp [visible,weight,empty]

private theorem distinct (xs : List UInt32) : xs.eraseDups.Nodup := by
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

theorem exact_count (pass : chronology es = some h) (owned : ∀ x ∈ es, Owned owner x)
    (a : Nat) : h.nonzero a = count owner a h (paths es).eraseDups :=
  census pass owned (distinct _) (fun _ mem => List.mem_eraseDups.mpr mem) a

theorem positive_iff (u : Units) : positive u = false ↔ QuantityWords.units u = 0 := by
  unfold positive QuantityWords.units
  induction u.limbs with
  | nil => simp [QuantityWords.value]
  | cons d ds ih =>
    rw [List.any_cons,QuantityWords.value]
    simp [ih]
    omega

private theorem no_contribution {k : UInt32} (zero : count owner a h keys = 0)
    (mem : k ∈ keys) : visible owner a h k = 0 := by
  induction keys with
  | nil => contradiction
  | cons p ps ih =>
    rw [count] at zero
    rcases List.mem_cons.mp mem with rfl|tail
    · omega
    · exact ih (by omega) tail

/-- All observed balances of a retired asset have zero magnitude.
Life-cycle and supply slots are excluded by the path classification. -/
theorem retired_zero {xs ys : List Entry} {k : UInt32} {v : Units}
    (pass : chronology (xs ++ e :: ys) = some h) (tag : e.kind = .retire)
    (owned : ∀ x ∈ xs ++ e :: ys, Owned owner x)
    (balanceKey : owner k = some e.asset) (seen : h.last k = some v) :
    QuantityWords.units v = 0 := by
  have zero := (retirement pass tag).2.1
  let ks := k :: paths (xs ++ e :: ys)
  have eq := census pass owned (distinct ks)
    (fun _ mem => List.mem_eraseDups.mpr (List.mem_cons_of_mem k mem)) e.asset
  have z := no_contribution (eq.symm.trans zero)
    (List.mem_eraseDups.mpr (List.mem_cons_self (a := k) (l := paths (xs ++ e :: ys))))
  apply (positive_iff v).mp
  simpa [visible,balanceKey,seen,weight] using z

end Fastpq.Security.FundedHistory
