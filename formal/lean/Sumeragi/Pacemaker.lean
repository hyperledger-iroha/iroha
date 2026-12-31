import Sumeragi.Liveness

/-! The §9.1 timeout table shared by the level cap and view timer. Rust uses
checked u128 multiplication and stops at the first capped or unrepresentable
term. Starting with denominator 1, at most 128 powers of two fit in u128. -/

namespace Sumeragi.Pacemaker

/-- §9.1 view-zero delay in milliseconds. Each absent leader sample is filled
with the local acceptance-to-commit estimate before applying this formula. -/
def proposalDelay (cadence a b c : Nat) : Nat :=
  cadence - max (min a b) (min (max a b) c)

/-- Even an arbitrary history stays inside the retry allowance of §9.4.
The build and the view timeout retain their separate deadlines. -/
theorem proposalDelay_le_retry (cadence retry a b c : Nat) (valid : cadence ≤ retry) :
    proposalDelay cadence a b c ≤ retry :=
  Nat.le_trans (Nat.sub_le _ _) valid

/-- A single outlier cannot move the estimate outside the other two samples. -/
theorem proposalDelay_between (cadence a b c : Nat) :
    cadence - max a b ≤ proposalDelay cadence a b c ∧
    proposalDelay cadence a b c ≤ cadence - min a b := by
  unfold proposalDelay
  have lower := Nat.le_max_left (min a b) (min (max a b) c)
  have upper : max (min a b) (min (max a b) c) ≤ max a b :=
    Nat.max_le.mpr ⟨Nat.le_trans (Nat.min_le_left ..) (Nat.le_max_left ..), Nat.min_le_left ..⟩
  omega

/-- If the two newest leader turns measured this same service time and it
fits, waiting plus service is exactly the cadence, for any older sample. -/
theorem proposalDelay_fits (cadence service old : Nat) (fits : service ≤ cadence) :
    proposalDelay cadence service service old + service = cadence := by
  unfold proposalDelay
  rw [Nat.min_eq_left (Nat.le_refl service), Nat.max_eq_left (Nat.le_refl service),
      Nat.max_eq_left (Nat.min_le_left service old), Nat.sub_add_cancel fits]

/-- §9.1 start of the view-zero build with a known clock floor: `lead` ahead of
the floor, inside one cadence of the height entry. -/
def aimedStart (enter floor lead cadence : Nat) : Nat :=
  max enter (min (floor - lead) (enter + cadence))

/-- No floor and no history move the build out of the window that an unaimed
build already has. The retry allowance of §9.4 therefore covers both. -/
theorem aimedStart_window (enter floor lead cadence : Nat) :
    enter ≤ aimedStart enter floor lead cadence ∧
    aimedStart enter floor lead cadence ≤ enter + cadence := by
  unfold aimedStart
  exact ⟨Nat.le_max_left ..,
    Nat.max_le.mpr ⟨Nat.le_add_right .., Nat.min_le_right ..⟩⟩

/-- A build that takes at most `lead` is ready at its floor whenever the height
is entered at least `lead` ahead of it. -/
theorem aimedStart_ready (enter floor lead cadence build : Nat)
    (early : enter + lead ≤ floor) (fits : build ≤ lead) :
    aimedStart enter floor lead cadence + build ≤ floor := by
  have start : aimedStart enter floor lead cadence ≤ floor - lead := by
    unfold aimedStart
    exact Nat.max_le.mpr ⟨Nat.le_sub_of_add_le early, Nat.min_le_left ..⟩
  omega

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
