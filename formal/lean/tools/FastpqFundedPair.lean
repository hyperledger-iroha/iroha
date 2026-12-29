import Std

/-! The fresh one- and two-key cases of `execution_effect/funded_paths.rs`.
The input to each allocation is empty or a single interval in slot zero.
A merge releases and immediately reuses that slot. Otherwise the new leaf
occupies slot one, so rebalancing updates height without a rotation.
The counter starts at zero and reaches at most seven, even on refusal.
TODO: relate the arena operations to the backing `ChargedBuffer` and extend
this specialization to longer effect tapes with rotations. -/
namespace Fastpq.Security.FundedPair

def second (a b : UInt32) : UInt32 := if a = b then a + 1 else b

theorem distinct (a b : UInt32) : a ≠ second a b := by
  unfold second
  split
  · intro h
    have eq : a - a = (a + 1) - a := congrArg (· - a) h
    rw [UInt32.sub_self, UInt32.add_comm, UInt32.add_sub_cancel] at eq
    contradiction
  · assumption

def cost (a b : UInt32) : Nat := if a = b ∧ a = 4294967295 then 7 else 6

structure Interval where
  lo : UInt32
  hi : UInt32

def point (a : UInt32) : Interval := ⟨a, a⟩

/-- The root is at index 0. The optional child in slot 1 has height 1. -/
inductive Tree
  | leaf (root : Interval)
  | left (root child : Interval)
  | right (root child : Interval)

inductive Failure
  | limit
  | full
  | window
  | capacity
  | malformed

/-- A failure leaves the arena untouched, but retains the charged counter. -/
inductive Result
  | failure (error : Failure) (steps : Nat)
  | success (path : UInt32) (steps : Nat) (tree : Tree)

def charge (limit s : Nat) (cont : Nat → Result) : Result :=
  if s + 1 ≤ limit then cont (s + 1) else .failure .limit (s + 1)

def inc (x : UInt32) : Option UInt32 := if x = 4294967295 then none else some (x + 1)

def predecessor (root : Option Interval) (x : UInt32) (inclusive : Bool) :=
  root.filter fun i => decide (i.lo < x ∨ (inclusive = true ∧ i.lo = x))

def successor (root : Option Interval) (x : UInt32) :=
  root.filter fun i => decide (x ≤ i.lo)

/-- A missing candidate triggers the extra lookup at the first interval. -/
def candidate (root : Option Interval) (base : UInt32) : Option UInt32 :=
  match (predecessor root base true).filter (fun i => decide (base ≤ i.hi)) with
  | some i => inc i.hi
  | none => some base

def wrap (root : Option Interval) : Option UInt32 :=
  match root.filter (fun i => decide (i.lo = 0)) with
  | some i => inc i.hi
  | none => some 0

def left (root : Option Interval) (x : UInt32) :=
  (predecessor root x false).filter fun i => decide (inc i.hi = some x)

def right (root : Option Interval) (x : UInt32) :=
  (successor root x).filter fun i => decide (inc x = some i.lo)

/-- Removing the sole root makes slot zero the head of the free list.
The next insertion acquires slot zero both here and from an empty arena. -/
def remove (root neighbour : Option Interval) : Option (Option Interval) :=
  match neighbour, root with
  | none, r => some r
  | some _, none => none
  | some i, some r => if i.lo = r.lo then some none else none

def insert (root : Option Interval) (i : Interval) : Option Tree :=
  match root with
  | none => some (.leaf i)
  | some r => if i.lo < r.lo then some (.left r i)
              else if i.lo ≠ r.lo then some (.right r i) else none

def write (root l r : Option Interval) (x : UInt32) : Option Tree := do
  let afterLeft ← remove root l
  let afterRight ← remove afterLeft r
  insert afterRight ⟨l.elim x (·.lo), r.elim x (·.hi)⟩

def live (i : Option Interval) : Nat := if i.isSome then 1 else 0

def commit (root l r : Option Interval) (count xSteps : Nat) (x : UInt32) : Result :=
  if live l + live r > live root then .failure .malformed xSteps
  else if live root - live l - live r + 1 > count then .failure .capacity xSteps
  else match write root l r x with
    | none => .failure .malformed xSteps
    | some t => .success x xSteps t

def finish (root : Option Interval) (count limit steps : Nat) (base x : UInt32) : Result :=
  if (x - base).toNat ≥ count then .failure .window steps
  else charge limit steps fun i =>
    let l := left root x
    charge limit i fun j =>
      let r := right root x
      commit root l r count j x

def allocate (root : Option Interval) (count limit steps : Nat) (base : UInt32) : Result :=
  charge limit steps fun i =>
    match candidate root base with
    | some x => finish root count limit i base x
    | none => charge limit i fun j =>
      match wrap root with
      | none => .failure .full j
      | some x => finish root count limit j base x

def single (limit : Nat) (a : UInt32) : Option UInt32 :=
  match allocate none 1 limit 0 a with
  | .success x _ _ => some x
  | _ => none

def pair (limit : Nat) (a b : UInt32) : Option (UInt32 × UInt32) :=
  match allocate none 2 limit 0 a with
  | .success x s (.leaf i) =>
    match allocate (some i) 2 limit s b with
    | .success y _ _ => some (x,y)
    | _ => none
  | _ => none

theorem fresh (count limit : Nat) (a : UInt32) (hc : 0 < count) :
    allocate none count limit 0 a =
      if 3 ≤ limit then .success a 3 (.leaf (point a)) else .failure .limit (limit + 1) := by
  simp [allocate, charge, candidate, predecessor, successor, finish, left, right,
    UInt32.sub_self, commit, live, write, remove, insert, point,
    Nat.not_le.mpr hc, Nat.not_lt.mpr hc, Option.filter]
  repeat' split
  all_goals first | rfl | (congr 1 <;> omega) | omega

theorem single_eq (limit : Nat) (a : UInt32) :
    single limit a = if 3 ≤ limit then some a else none := by
  rw [single, fresh _ _ _ (by decide)]
  by_cases h : 3 ≤ limit <;> simp [h]

private theorem probe (a b : UInt32) :
    candidate (some (point a)) b = if a = b then inc a else some b := by
  by_cases lt : a < b
  · have ne : a ≠ b := by
      rw [UInt32.lt_iff_toNat_lt] at lt
      rw [Ne, ← UInt32.toNat_inj]
      omega
    have ng : ¬ b ≤ a := by
      rw [UInt32.lt_iff_toNat_lt] at lt
      rw [UInt32.le_iff_toNat_le]
      omega
    simp [candidate, predecessor, point, Option.filter, lt, ne, ng]
  · by_cases eq : a = b
    · subst b; simp [candidate, predecessor, point, Option.filter]
    · simp [candidate, predecessor, point, Option.filter, lt, eq]

private theorem wrap_last : wrap (some (point 4294967295)) = some 0 := by decide

/-- Canonical layout after two distinct paths. Adjacency does not wrap. -/
def layout (a x : UInt32) : Tree :=
  if x < a then
    if inc x = some a then .leaf ⟨x, a⟩ else .left (point a) (point x)
  else
    if inc a = some x then .leaf ⟨a, x⟩ else .right (point a) (point x)

theorem coalesced (a x : UInt32) (steps : Nat) (diff : a ≠ x) :
    let root := some (point a)
    commit root (left root x) (right root x) 2 steps x =
      .success x steps (layout a x) := by
  have ne : x ≠ a := Ne.symm diff
  have d : a.toNat ≠ x.toNat := mt UInt32.toNat_inj.mp diff
  by_cases h : x < a
  · have lt : x.toNat < a.toNat := UInt32.lt_iff_toNat_lt.mp h
    have g : ¬ a < x := by rw [UInt32.lt_iff_toNat_lt]; omega
    have le : x ≤ a := by rw [UInt32.le_iff_toNat_le]; omega
    by_cases s : inc x = some a <;>
      simp [commit, left, right, predecessor, successor, Option.filter, live,
        write, remove, insert, layout, point, h, g, le, s]
  · have ge : ¬ x.toNat < a.toNat := mt UInt32.lt_iff_toNat_lt.mpr h
    have lt : a < x := by rw [UInt32.lt_iff_toNat_lt]; omega
    have g : ¬ x ≤ a := by rw [UInt32.le_iff_toNat_le]; omega
    by_cases s : inc a = some x <;>
      simp [commit, left, right, predecessor, successor, Option.filter, live,
        write, remove, insert, layout, point, h, lt, g, s, ne]

private theorem finish_eq (a b x : UInt32) (limit i : Nat) (diff : a ≠ x)
    (window : (x - b).toNat < 2) (funded : i ≤ limit) :
    finish (some (point a)) 2 limit i b x =
      if i + 2 ≤ limit then .success x (i + 2) (layout a x)
      else .failure .limit (limit + 1) := by
  unfold finish
  simp only [show ¬ (x - b).toNat ≥ 2 from Nat.not_le.mpr window, ite_false]
  simp only [charge, coalesced a x _ diff]
  repeat' split
  all_goals first | rfl | (congr 1 <;> omega) | omega

private theorem window (a b : UInt32) : (second a b - b).toNat < 2 := by
  unfold second
  split
  · subst b
    rw [UInt32.add_comm, UInt32.add_sub_cancel, UInt32.toNat_one]
    decide
  · rw [UInt32.sub_self]; decide

theorem at_second (limit : Nat) (a b : UInt32) (start : 3 ≤ limit) :
    allocate (some (point a)) 2 limit 3 b =
      if cost a b ≤ limit then .success (second a b) (cost a b) (layout a (second a b))
      else .failure .limit (limit + 1) := by
  have diff := distinct a b
  have win := window a b
  unfold allocate
  rw [charge]
  by_cases step : 4 ≤ limit
  · simp only [show 3 + 1 ≤ limit from step, ite_true, probe]
    by_cases eq : a = b
    · subst b
      by_cases top : a = 4294967295
      · subst a
        have w : ((0 : UInt32) - 4294967295).toNat < 2 := by decide
        have d : (4294967295 : UInt32) ≠ 0 := by decide
        simp only [ite_true, inc, wrap_last, cost, second, and_self]
        by_cases five : 5 ≤ limit
        · simp only [charge, show 3 + 1 + 1 ≤ limit from five, ite_true]
          exact finish_eq _ _ _ limit 5 d w five
        · have small : limit = 4 := by omega
          subst limit
          rfl
      · simp only [second, ite_true] at diff win
        simp only [ite_true, inc, top, ite_false, cost, second, and_false]
        exact finish_eq _ _ _ limit 4 diff win step
    · simp only [second, eq, ite_false] at diff win
      simp only [eq, ite_false, cost, second, false_and]
      exact finish_eq _ _ _ limit 4 diff win step
  · have small : limit = 3 := by omega
    subst limit
    have tooSmall : ¬cost a b ≤ 3 := by unfold cost; split <;> decide
    simp [tooSmall]

theorem pair_eq (limit : Nat) (a b : UInt32) :
    pair limit a b = if cost a b ≤ limit then some (a, second a b) else none := by
  rw [pair, fresh _ _ _ (by decide)]
  by_cases h : 3 ≤ limit
  · simp only [h, ite_true]
    simp only [at_second _ a b h]
    by_cases ok : cost a b ≤ limit <;> simp [ok]
  · have tooSmall : ¬cost a b ≤ limit := by unfold cost; split <;> omega
    simp [h, tooSmall]

theorem limits (limit : Nat) (a b : UInt32) :
    (pair limit a b).isSome = true ↔ cost a b ≤ limit := by
  rw [pair_eq]
  split <;> simp_all

theorem single_limits (limit : Nat) (a : UInt32) :
    (single limit a).isSome = true ↔ 3 ≤ limit := by
  rw [single_eq]
  split <;> simp_all

/-- The second allocation is the first free path in the two-probe window. -/
theorem first_free (a b : UInt32) :
    a ≠ second a b ∧ (second a b - b).toNat < 2 ∧
    ∀ j : UInt32, j.toNat < (second a b - b).toNat → b + j = a := by
  refine ⟨distinct a b, window a b, ?_⟩
  intro j hj
  unfold second at hj
  split at hj
  · subst b
    rw [UInt32.add_comm, UInt32.add_sub_cancel, UInt32.toNat_one] at hj
    have zero : j = 0 := UInt32.toNat_inj.mp (show j.toNat = 0 by omega)
    rw [zero, UInt32.add_zero]
  · rw [UInt32.sub_self] at hj
    exact False.elim (Nat.not_lt_zero j.toNat hj)

end Fastpq.Security.FundedPair
