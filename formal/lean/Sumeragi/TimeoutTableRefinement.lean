import Sumeragi.PacemakerRefinement

/-! Source-level interpretation of the Rust timeout iterator and its two consumers.
The iterator collects a finite stream of checked u128 pairs without a fuel parameter.
The proof that 128 steps suffice uses growth of the positive denominator. A failed
checked multiplication ends the stream after the current term. Numeric conversion
failure is represented separately by `none`. -/
namespace Sumeragi.TimeoutTableRefinement

private def numeratorFactor : Nat := 3
private def denominatorFactor : Nat := 2
private def initialDen : Nat := 1

private def checkedWord (width value : Nat) : Option Nat :=
  if value < 2^width then some value else none

private def advance (num den : Nat) : Option (Nat × Nat) := do
  let n ← checkedWord 128 (num * numeratorFactor)
  let d ← checkedWord 128 (den * denominatorFactor)
  return (n, d)

private theorem advance_some {num den n d : Nat} :
    advance num den = some (n, d) ↔
      num * 3 < 2^128 ∧ den * 2 < 2^128 ∧ n = num * 3 ∧ d = den * 2 := by
  simp only [advance, checkedWord, numeratorFactor, denominatorFactor]
  split <;> split <;> simp_all <;> omega

/-- Interpret the quotient and the stopping comparison whose tokens are emitted below. -/
private inductive Operand where | numerator | denominator

private def Operand.read (num den : Nat) : Operand → Nat
  | .numerator => num
  | .denominator => den

private def Operand.rust : Operand → String
  | .numerator => "num"
  | .denominator => "den"

private def dividend := Operand.numerator
private def divisor := Operand.denominator

private def quotient (num den : Nat) := dividend.read num den / divisor.read num den

private inductive Test where | below | atMost

private def Test.eval : Test → Nat → Nat → Bool
  | .below, a, b => decide (a < b)
  | .atMost, a, b => decide (a ≤ b)

private def Test.rust : Test → String
  | .below => "<"
  | .atMost => "<="

private def uncappedTest := Test.below

/-- Evaluate `successors.map.take_while.map` in stream order. The termination
measure falls on every successful checked multiplication of the denominator. -/
private def collect (cap num den : Nat) (positive : 0 < den) : Option (List Nat) :=
  if uncappedTest.eval (quotient num den) cap then do
    let value ← checkedWord 64 (quotient num den)
    let rest ← match h : advance num den with
      | none => some []
      | some (n, d) => collect cap n d (by have hi := advance_some.mp h; omega)
    return value :: rest
  else some []
termination_by 2^128 - den
decreasing_by
  have hi := advance_some.mp h
  omega

/-- Interpret the same seed as `std::iter::successors`. -/
def uncapped (base cap : Nat) : Option (List Nat) :=
  collect cap base initialDen (by decide)

/-- Rust function as matched by the source checker. The checked factors, seed,
quotient operands and strict boundary are rendered from the interpreted rule. -/
def uncappedRust : String :=
  "fn uncapped_timeouts(t_base: Millis, cap: Millis) -> impl Iterator<Item = Millis> {
    std::iter::successors(Some((u128::from(t_base), " ++ toString initialDen ++ "_u128)), |(num, den)| {
        Some((num.checked_mul(" ++ toString numeratorFactor ++ ")?, den.checked_mul(" ++
        toString denominatorFactor ++ ")?))
    }).map(|(num, den)| " ++ dividend.rust ++ " / " ++ divisor.rust ++ ")
    .take_while(move |value| *value " ++ uncappedTest.rust ++ " u128::from(cap))
    .map(|value| Millis::try_from(value).expect(\"below the Millis cap\")) }"

private theorem collect_exact (cap fuel num den : Nat) (positive : 0 < den)
    (capFits : cap < 2^64) (denFits : den < 2^128) (room : 2^128 ≤ den * 2^fuel) :
    collect cap num den positive = some (Pacemaker.belowCap cap fuel num den) := by
  induction fuel generalizing num den with
  | zero => simp at room; omega
  | succ fuel ih =>
    rw [collect]
    simp only [uncappedTest, Test.eval, quotient, dividend, divisor, Operand.read,
      decide_eq_true_eq, Pacemaker.belowCap]
    by_cases below : num / den < cap
    · simp only [below, if_true, checkedWord, Nat.lt_trans below capFits, pure, Bind.bind, Option.bind]
      split
      next stop =>
        have noNext : ¬ (3 * num < 2^128 ∧ 2 * den < 2^128) := by
          intro ⟨hn, hd⟩
          have h := (advance_some (num := num) (den := den) (n := num*3) (d := den*2)).2
            ⟨Nat.mul_comm 3 num ▸ hn, Nat.mul_comm 2 den ▸ hd, rfl, rfl⟩
          simp [stop] at h
        simp [noNext]
      next n d step =>
        obtain ⟨hn, hd, rfl, rfl⟩ := advance_some.mp step
        have nextRoom : 2^128 ≤ (den * 2) * 2^fuel := by
          simpa only [Nat.pow_succ, Nat.mul_assoc, Nat.mul_comm (2^fuel) 2] using room
        have tail := ih (num * 3) (den * 2) (by omega) hd nextRoom
        simp only [tail, Nat.mul_comm 3 num, Nat.mul_comm 2 den, hn, hd, and_self,
          if_true]
    · simp [below]

/-- The model's 128-entry fuel suffices for the complete iterator. No conversion
to milliseconds panics, and zero uncapped entries is allowed. -/
theorem table_exact (t : Pacemaker.Timer) : uncapped t.base t.cap = some t.table := by
  exact collect_exact t.cap 128 t.base 1 (by decide) (by have := t.capFits; omega)
    (by decide) (by simp)

/-- Every emitted position contains the exact rational progression rounded down
at that position, and lies strictly below the effective cap. -/
private theorem entry_at (cap fuel num den i : Nat)
    (inTable : i < (Pacemaker.belowCap cap fuel num den).length) :
    (Pacemaker.belowCap cap fuel num den)[i]? = some ((num * 3^i) / (den * 2^i)) ∧
      (num * 3^i) / (den * 2^i) < cap := by
  induction fuel generalizing num den i with
  | zero => simp [Pacemaker.belowCap] at inTable
  | succ fuel ih =>
    simp only [Pacemaker.belowCap] at inTable ⊢
    split at inTable
    next kept =>
      simp only [kept, if_true]
      cases i with
      | zero => simpa using kept
      | succ i =>
        simp only [List.length_cons, Nat.succ_lt_succ_iff] at inTable
        split at inTable
        next safe =>
          simp only [safe, List.getElem?_cons_succ]
          simpa [Nat.pow_succ, Nat.mul_comm, Nat.mul_left_comm, Nat.mul_assoc] using
            ih (3*num) (2*den) i inTable
        next => simp at inTable
    next => simp at inTable

theorem tableEntry (t : Pacemaker.Timer) (i : Nat) (inTable : i < t.levelCap) :
    t.table[i]? = some ((t.base * 3^i) / 2^i) ∧ (t.base * 3^i) / 2^i < t.cap := by
  simpa [Pacemaker.Timer.table] using entry_at t.cap 128 t.base 1 i inTable

/-- Every local timeout is bounded by the configured cap, in every view. -/
theorem timeoutAt_le_cap (t : Pacemaker.Timer) (level : Nat) : t.timeoutAt level ≤ t.cap := by
  by_cases inTable : level < t.levelCap
  · obtain ⟨entry, below⟩ := tableEntry t level inTable
    simpa [Pacemaker.Timer.timeoutAt, entry] using Nat.le_of_lt below
  · have past : t.table.length ≤ level := Nat.le_of_not_gt inTable
    simp [Pacemaker.Timer.timeoutAt, List.getElem?_eq_none past]

private def ratio (t : Pacemaker.Timer) (i : Nat) := (t.base * 3^i) / 2^i

private theorem cap_le_ratio_69 (t : Pacemaker.Timer) : t.cap ≤ ratio t 69 := by
  have growth : 2^40 * 2^69 ≤ 3^69 := by decide
  have baseBound : 3^69 ≤ t.base * 3^69 := by
    simpa using Nat.mul_le_mul_right (3^69) t.basePositive
  exact Nat.le_trans t.capFits
    ((Nat.le_div_iff_mul_le (by decide)).2 (Nat.le_trans growth baseBound))

/-- With a positive base and the configured 2^40 ms maximum, level 69 already
returns the cap. Any earlier checked arithmetic stop can only shorten the table. -/
theorem levelCap_le_69 (t : Pacemaker.Timer) : t.levelCap ≤ 69 := by
  apply Nat.le_of_not_gt
  intro beyond
  exact Nat.not_lt_of_ge (cap_le_ratio_69 t) ((tableEntry t 69 beyond).2)

private theorem ratio_mono (t : Pacemaker.Timer) {i j : Nat} (h : i ≤ j) : ratio t i ≤ ratio t j := by
  induction h with
  | refl => exact Nat.le_refl _
  | @step j h prior =>
    apply Nat.le_trans prior
    unfold ratio
    apply (Nat.le_div_iff_mul_le (Nat.two_pow_pos _)).2
    have bound := Nat.mul_le_mul_right 2 (Nat.div_mul_le_self (t.base * 3^j) (2^j))
    simp only [Nat.pow_succ, ← Nat.mul_assoc]
    omega

/-- Suffix at a mathematical level; the fuel tracks the remaining possible u128
denominators. Within the admissible cap an uncapped term always has a successor. -/
private def suffix (t : Pacemaker.Timer) (i : Nat) :=
  Pacemaker.belowCap t.cap (128-i) (t.base * 3^i) (2^i)

private theorem suffix_cons (t : Pacemaker.Timer) (i : Nat) (below : ratio t i < t.cap) :
    suffix t i = ratio t i :: suffix t (i+1) := by
  have early : i < 69 := by
    apply Nat.lt_of_not_ge
    intro late
    exact (Nat.not_lt_of_ge (Nat.le_trans (cap_le_ratio_69 t) (ratio_mono t late))) below
  have denBound : 2^i ≤ 2^69 := Nat.pow_le_pow_right (by decide) (by omega)
  have capBound : t.cap * 2^i ≤ 2^40 * 2^69 :=
    Nat.le_trans (Nat.mul_le_mul_right _ t.capFits) (Nat.mul_le_mul_left _ denBound)
  have numBound := Nat.lt_of_lt_of_le ((Nat.div_lt_iff_lt_mul (Nat.two_pow_pos _)).1 below) capBound
  have fits : 3 * (t.base * 3^i) < 2^128 ∧ 2 * 2^i < 2^128 := by omega
  have avail : 128 - i = (128 - (i+1))+1 := by omega
  unfold suffix
  rw [avail, Pacemaker.belowCap]
  simp only [ratio] at below ⊢
  simp only [below, if_true, fits]
  simp [Nat.pow_succ, Nat.mul_comm, Nat.mul_left_comm]

private theorem exact_when_below (t : Pacemaker.Timer) (i remaining : Nat)
    (below : ratio t (i + remaining) < t.cap) :
    (suffix t i)[remaining]? = some (ratio t (i + remaining)) := by
  induction remaining generalizing i with
  | zero =>
    simp only [Nat.add_zero] at below ⊢
    rw [suffix_cons t i below]
    rfl
  | succ k ih =>
    have here := Nat.lt_of_le_of_lt (ratio_mono t (Nat.le_add_right i (k+1))) below
    rw [suffix_cons t i here, List.getElem?_cons_succ]
    have shift : i + (k+1) = i + 1 + k := by omega
    rw [shift] at below ⊢
    exact ih (i+1) below

/-- All configured timer values are the exact capped rational progression.
Neither checked multiplication overflows before this mathematical cap. -/
theorem timeoutAt_exact (t : Pacemaker.Timer) (level : Nat) :
    t.timeoutAt level = min t.cap ((t.base * 3^level) / 2^level) := by
  by_cases inside : level < t.levelCap
  · obtain ⟨entry, below⟩ := tableEntry t level inside
    simp [Pacemaker.Timer.timeoutAt, entry, Nat.min_eq_right (Nat.le_of_lt below)]
  · have past : t.table.length ≤ level := Nat.le_of_not_gt inside
    have absent := List.getElem?_eq_none (l := t.table) past
    have above : t.cap ≤ ratio t level := by
      apply Nat.le_of_not_gt
      intro below
      have found := exact_when_below t 0 level (by simpa using below)
      have initial : suffix t 0 = t.table := by simp [suffix, Pacemaker.Timer.table]
      simp [initial, absent] at found
    unfold ratio at above
    simp [Pacemaker.Timer.timeoutAt, absent, Nat.min_eq_left above]

/-- The count is the first capped level, including level zero if the base
already reaches the cap. -/
theorem levelCap_le_iff (t : Pacemaker.Timer) (level : Nat) :
    t.levelCap ≤ level ↔ t.cap ≤ (t.base * 3^level) / 2^level := by
  constructor
  · intro past
    have absent := List.getElem?_eq_none (l := t.table) past
    have clipped := timeoutAt_exact t level
    simp only [Pacemaker.Timer.timeoutAt, absent, Option.getD_none] at clipped
    omega
  · intro cap
    apply Nat.le_of_not_gt
    intro inside
    exact Nat.not_lt_of_ge cap (tableEntry t level inside).2

/-- The two consumers of the completed stream. The width checks represent Rust's
fallible integer conversions; a failed count conversion would reach `expect`. -/
private inductive Consumer where | count32 | nth64

private def Consumer.eval (entries : List Nat) (cap level : Nat) : Consumer → Option Nat
  | .count32 => checkedWord 32 entries.length
  | .nth64 => some (entries[((checkedWord 64 level).getD (2^64 - 1))]?.getD cap)

private def Consumer.rust (stream : String) : Consumer → String
  | .count32 => "u32::try_from(" ++ stream ++ ".count()).expect(\"u128 growth is bounded\")"
  | .nth64 => stream ++ ".nth(usize::try_from(level).unwrap_or(usize::MAX)).unwrap_or(t_max_eff)"

private def countLevels := Consumer.count32
private def lookupTimeout := Consumer.nth64
private def streamRust := "uncapped_timeouts(t_base, t_max_eff)"

/-- Rust `level_cap` counts the same entries and explicitly handles a zero base. -/
def levelCap (base cap : Nat) : Option Nat := do
  if base = 0 then return 0
  let entries ← uncapped base cap
  countLevels.eval entries cap 0

def levelCapRust : String :=
  "pub fn level_cap(t_base: Millis, t_max_eff: Millis) -> u32 {
    if t_base == 0 { return 0; } " ++ countLevels.rust streamRust ++ " }"

/-- Indexed selection uses the u64 usize conversion for the checked 64-bit target.
A complete collection is total on the valid domain, so lazy nth sees precisely
the indexed entry or the cap fallback. -/
def viewTimeout (base cap level : Nat) : Option Nat := do
  let entries ← uncapped base cap
  lookupTimeout.eval entries cap level

def viewTimeoutRust : String :=
  "pub fn view_timeout(t_base: Millis, t_max_eff: Millis, level: u32) -> Millis { " ++
    lookupTimeout.rust streamRust ++ " }"

theorem levelCap_exact (t : Pacemaker.Timer) : levelCap t.base t.cap = some t.levelCap := by
  have fits : t.table.length < 2^32 := by
    have h := Pacemaker.levelCapBound t
    change t.table.length ≤ 128 at h
    omega
  simp [levelCap, Nat.ne_of_gt t.basePositive, table_exact, countLevels, Consumer.eval, checkedWord, fits, Pacemaker.Timer.levelCap]

theorem viewTimeout_exact (t : Pacemaker.Timer) (level : Nat) (fits : level < 2^32) :
    viewTimeout t.base t.cap level = some (t.timeoutAt level) := by
  have widened : level < 2^64 := by omega
  simp [viewTimeout, table_exact, lookupTimeout, Consumer.eval, checkedWord, widened, Pacemaker.Timer.timeoutAt]

/-- The source-matched Rust iterator returns this exact integer timeout for
every configured timer and every u32 level. -/
theorem viewTimeout_closedForm (t : Pacemaker.Timer) (level : Nat) (fits : level < 2^32) :
    viewTimeout t.base t.cap level = some (min t.cap ((t.base * 3^level) / 2^level)) := by
  rw [viewTimeout_exact t level fits, timeoutAt_exact]

/-- Compose the timer count, compiled level and indexed timeout on their word domains. -/
def timeoutForView (t : Pacemaker.Timer) (start view : Nat) : Option Nat := do
  let cap ← levelCap t.base t.cap
  let level ← ArithmeticPrograms.pm_level.eval [start, cap, view]
  viewTimeout t.base t.cap level

theorem clock_exact (timers : Nat → Pacemaker.Timer) (starts : Nat → Nat) (peer view : Nat)
    (startFits : starts peer < 2^32) (viewFits : view < 2^64) :
    timeoutForView (timers peer) (starts peer) view =
      some ((Pacemaker.clock timers starts).timeout peer view) := by
  have capFits : (timers peer).levelCap < 2^32 := by have := Pacemaker.levelCapBound (timers peer); omega
  simp only [timeoutForView, levelCap_exact, Bind.bind, Option.bind,
    PacemakerRefinement.level_exact startFits capFits viewFits]
  exact viewTimeout_exact _ _ (Nat.lt_of_le_of_lt (Nat.min_le_left ..) capFits)

/-- At every mature representable view, the computed timeout equals the peer's
own effective cap. This supplies the timer value in the conditional overlap proof. -/
theorem mature_timeout (timers : Nat → Pacemaker.Timer) (starts : Nat → Nat) (peer view : Nat)
    (startFits : starts peer < 2^32) (viewFits : view < 2^64) (mature : (timers peer).levelCap ≤ view) :
    timeoutForView (timers peer) (starts peer) view = some (timers peer).cap := by
  rw [clock_exact timers starts peer view startFits viewFits, Pacemaker.timedWindow timers starts peer view mature]

/-- A uniform sufficient view number independent of the local adaptation or
effective cap. The configured maximal cap and one-millisecond base attain 69. -/
theorem timeout_from_69 (timers : Nat → Pacemaker.Timer) (starts : Nat → Nat) (peer view : Nat)
    (startFits : starts peer < 2^32) (viewFits : view < 2^64) (mature : 69 ≤ view) :
    timeoutForView (timers peer) (starts peer) view = some (timers peer).cap :=
  mature_timeout timers starts peer view startFits viewFits (Nat.le_trans (levelCap_le_69 _) mature)

theorem levelCap_69_attained :
    (⟨1, 2^40, by decide, by decide, by decide⟩ : Pacemaker.Timer).levelCap = 69 := by decide

/-- Either u128 overflow ends the checked successor. Quotient equality at the
cap is a strict stop; the base-zero branch avoids counting the zero progression. -/
example : advance (2^127) 1 = none ∧ advance 1 (2^127) = none ∧
    uncappedTest.eval 7 7 = false ∧ levelCap 0 7 = some 0 := by decide

end Sumeragi.TimeoutTableRefinement
