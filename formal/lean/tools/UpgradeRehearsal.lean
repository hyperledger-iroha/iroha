import Std

/-! The read-only assessments have no installer. Their E+2 bounds assume an
authenticated unchanging target between the carrier and next block start.
The independent local draft bound checks only whether time remains. -/

namespace UpgradeRehearsal

/-- An operator can first relay a support draft in the next block. The
frozen window is half-open and activation observes only prior transactions.
When the end fits the height type, the checked addition used by sign_support
refuses exactly when no representable carrier and activation start remain. -/
theorem draft_has_time (tip first stop limit : Nat)
    (window : first < stop) (representable : stop ≤ limit) :
    tip + 2 ≤ limit ∧ tip + 2 < stop ↔
      ∃ carrier start, tip < carrier ∧ carrier < start ∧ first ≤ start ∧
        start < stop ∧ start ≤ limit := by
  constructor
  · intro remaining
    exact ⟨tip + 1, max first (tip + 2), by omega⟩
  · rintro ⟨carrier, start, bounds⟩
    omega

/-- A newly seated validator first submits its support at height h.
Both the carrier and following block start must use that same roster. -/
def usable (first last stop h : Nat) : Prop :=
  0 < first ∧ first ≤ h ∧ h + 1 ≤ last ∧ h + 1 < stop

/-- Nat subtraction saturates. The positive first height excludes the
underflows that checked subtraction rejects in carrier_window.rs. -/
def latest (first last stop : Nat) : Option Nat :=
  let n := min last (stop - 1) - 1
  if 0 < first ∧ first ≤ n then some n else none

theorem latest_exact (first last stop h : Nat) :
    latest first last stop = some h ↔
      usable first last stop h ∧ ∀ k, usable first last stop k → k ≤ h := by
  simp only [latest, usable]
  split
  · simp only [Option.some.injEq]
    constructor
    · intro eq
      constructor
      · omega
      · intro k hk
        omega
    · intro bound
      have atMax := bound.2 (min last (stop - 1) - 1) (by omega)
      omega
  · constructor
    · intro impossible
      cases impossible
    · intro bound
      omega

theorem no_carrier (first last stop : Nat) :
    latest first last stop = none ↔ ¬ ∃ h, usable first last stop h := by
  simp only [latest, usable]
  split
  · simp only [reduceCtorEq]
    constructor
    · intro impossible
      cases impossible
    · intro denied
      exact denied ⟨first, by omega⟩
  · constructor
    · intro _ possible
      obtain ⟨h, bounds⟩ := possible
      omega
    · intro _
      rfl

/-- Conditional earliest start in the real E+2 target. All earlier
members are assumed to submit in time. A missing newcomer needs an
in-epoch carrier. Heights here are natural numbers, before narrowing. -/
def earliest (first last stop : Nat) (needsCarrier : Bool) : Option Nat :=
  let h := first + (if needsCarrier then 1 else 0)
  if 0 < first ∧ h ≤ last ∧ h < stop then some h else none

theorem first_start_exact (first last stop h : Nat) (needsCarrier : Bool) :
    earliest first last stop needsCarrier = some h ↔
      0 < first ∧ first ≤ h ∧ h ≤ last ∧ h < stop ∧
      (needsCarrier = true → first < h) ∧
      ∀ k, first ≤ k → (needsCarrier = true → first < k) → h ≤ k := by
  cases needsCarrier <;> simp [earliest] <;> constructor
  · rintro ⟨⟨pos, upper, lt⟩, rfl⟩
    exact ⟨pos, (Nat.le_refl first), upper, lt, fun _ bound => bound⟩
  · rintro ⟨_, _, _, _, smallest⟩
    have := smallest first (Nat.le_refl first)
    omega
  · rintro ⟨⟨pos, upper, lt⟩, rfl⟩
    exact ⟨pos, by omega, upper, lt, by omega, fun _ _ bound => bound⟩
  · rintro ⟨_, _, _, _, _, smallest⟩
    have := smallest (first + 1) (by omega) (by omega)
    omega

theorem first_start_with_newcomer (first last stop : Nat) :
    earliest first last stop true = none ↔ latest first last stop = none := by
  simp only [earliest, latest]
  split <;> split <;> simp_all <;> omega

/-- Exclusions are evaluated afresh for exactly one authenticated
selection. The original candidate pool and later eligibility persist. -/
def admitted (eligible missing : Nat → Prop) (selection current key : Nat) : Prop :=
  eligible key ∧ (selection ≠ current ∨ ¬missing key)

theorem no_automatic_renewal (eligible missing : Nat → Prop) (selection current key : Nat)
    (later : selection < current) :
    admitted eligible missing selection current key ↔ eligible key := by
  exact ⟨And.left, fun h => ⟨h, Or.inl (Nat.ne_of_lt later)⟩⟩

/-- The voted record must still provide full support for the target.
The election itself cannot satisfy that premise. -/
def covered (target supported : Nat → Prop) := ∀ key, target key → supported key

theorem returning_key_needs_support (target supported : Nat → Prop) (key : Nat)
    (returns : target key) (withholds : ¬supported key) : ¬covered target supported :=
  fun complete => withholds (complete key returns)

theorem exact_quorum_reports_can_fall_short (f : Nat) (positive : 0 < f) :
    let n := 3 * f + 1
    let q := n - f
    q < n ∧ q - f < q := by
  omega

end UpgradeRehearsal
