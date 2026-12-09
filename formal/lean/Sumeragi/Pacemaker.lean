import Sumeragi.Liveness

/-! The §9.1 timeout table shared by the level cap and view timer. Rust uses
checked u128 multiplication and stops at the first capped or unrepresentable
term. Starting with denominator 1, at most 128 powers of two fit in u128. -/

namespace Sumeragi.Pacemaker

/-- Strictly uncapped terms of the exact rational progression. Stop before the
next numerator or denominator would overflow. Division occurs only on emission. -/
def belowCap (cap : Nat) : Nat → Nat → Nat → List Nat
  | 0, _, _ => []
  | fuel+1, num, den =>
    if num / den < cap then
      num / den :: (if 3 * num < 2^128 ∧ 2 * den < 2^128 then
        belowCap cap fuel (3 * num) (2 * den) else [])
    else []

structure Timer where
  base : Nat
  cap : Nat
  basePositive : 0 < base
  baseFits : base < 2^64
  capFits : cap ≤ 2^40

/-- All uncapped entries shared by the level cap and the timeout lookup. -/
def Timer.table (t : Timer) : List Nat := belowCap t.cap 128 t.base 1

/-- The last level returns the cap, even if arithmetic stopped the iterator. -/
def Timer.levelCap (t : Timer) := t.table.length

def Timer.timeoutAt (t : Timer) (level : Nat) := t.table[level]?.getD t.cap

private theorem tableLength (cap fuel num den : Nat) : (belowCap cap fuel num den).length ≤ fuel := by
  induction fuel generalizing num den with
  | zero => simp [belowCap]
  | succ fuel ih =>
    simp only [belowCap]
    split
    · split <;> simp [ih]
    · simp

/-- Instantiate the per-validator clock in the progress theorem with the Rust
table and an arbitrary adaptation-selected start level. -/
def clock (timers : Nat → Timer) (start : Nat → Nat) : Liveness.Clock where
  levelCap p := (timers p).levelCap
  start := start
  timeoutAt p := (timers p).timeoutAt

theorem levelCapBound (t : Timer) : t.levelCap ≤ 128 := tableLength t.cap 128 t.base 1

theorem capTimeout (t : Timer) : t.timeoutAt t.levelCap = t.cap := by
  simp [Timer.timeoutAt, Timer.levelCap]

/-- Every member reaches its *own* effective cap. Thus the overlap test reduces
to a bound on these effective caps for all members of the live quorum. -/
theorem timedWindow (timers : Nat → Timer) (start : Nat → Nat) (p v : Nat)
    (mature : (timers p).levelCap ≤ v) :
    (clock timers start).timeout p v = (timers p).cap :=
  (Liveness.saturated_timeout _ p v mature).trans (capTimeout _)

/-- Round-by-round flooring would stall a one-millisecond base. The Rust table
keeps its rational numerator and denominator until after level selection. -/
example : (⟨1, 5, by decide, by decide, by decide⟩ : Timer).table = [1, 1, 2, 3] := by decide

end Sumeragi.Pacemaker
