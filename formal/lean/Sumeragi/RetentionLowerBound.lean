import Sumeragi.ExclusionTrace

/-!
A lower bound for §15 Q2 when every delayed high must remain retrievable.

Work at one height of the four-member committee from ExclusionTrace. In n
attempts only A and B prepare. A, B and C sign empty-high timeouts. The silent
history has no PrepareQC. For any earlier k, D can instead have signed exactly
that Prepare and reveal it through a timeout at n. The honest events before
the disclosure are identical for every k. The bound assumes a body is required even when another TC could exclude the high.

The counting result concerns a common recovery inventory of complete bodies at
that cut. It assumes no independent source of subsequently missing bodies.
It is a necessary condition, not a statement about arbitrary coded storage,
a concrete Rust execution, partial synchrony or guaranteed retrieval.
-/
namespace Sumeragi.RetentionLowerBound

open Signer BodyRetention
open ExclusionTrace (c abc abd value honest3 H localEvent atEven atOdd startOfView)

variable {n k v t p : Nat}

/-- D withholds its sole Prepare at k. An additional timeout round at n
needs no fresh body or new honest Prepare. -/
def disclosed (n k : Nat) : History c where
  events p t :=
    if p = 3 then
      if t = 2*k then .prepare k (value k)
      else if t = 2*n then .timeout n (some k)
      else .idle
    else if p < 3 then
      if t = 2*n then .timeout n none else localEvent p n false t
    else .idle

def SameHonestPrefix (n : Nat) (h : History c) : Prop :=
  ∀ p, c.Honest p → ∀ t < 2*n, h.events p t = (H n false).events p t

theorem samePrefix : SameHonestPrefix n (disclosed n k) := by
  intro p honest t early
  have hd : p ≠ 3 := by simpa [Committee.Honest, c] using honest
  simp [disclosed, H, hd, Nat.ne_of_lt early]

private theorem sameRecord (lt : p < 3) (le : t ≤ 2*n) :
    before ((disclosed n k).events p) t = before (localEvent p n false) t := by
  induction t with
  | zero => rfl
  | succ t ih =>
    rw [before, before, ih (by omega)]
    simp [disclosed, lt, show p ≠ 3 by omega, show t ≠ 2*n by omega]

/-- Every original empty-high TC is still verifiable. -/
def emptyTC (lt : v < n) : TimeoutCert (disclosed n k) v where
  signers := abc
  reported _ := none
  high := none
  signed p hp := by
    have small := honest3 hp
    refine ⟨2*v+1, ?_⟩
    simp [disclosed, small, show p ≠ 3 by omega, show 2*v+1 ≠ 2*n by omega, atOdd lt]
  bounded _ _ := Nat.zero_le _
  upper _ _ := Nat.le_refl _
  attained := ⟨0, by change 0 ∈ c.members ∧ abc.bitmap 0; decide, rfl⟩
  checked _ _ impossible := by cases impossible

theorem currentRules : HonestRules (disclosed n k) where
  signing p honest := by
    have hd : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    intro t
    by_cases small : p < 3
    · by_cases early : t < 2*n
      · rw [sameRecord small (Nat.le_of_lt early)]
        simpa [disclosed, hd, small, Nat.ne_of_lt early] using
          (ExclusionTrace.follows (p:=p) (n:=n) (resume:=false) t)
      by_cases last : t = 2*n
      · subst t
        rw [sameRecord small (Nat.le_refl _), startOfView (Nat.le_refl _)]
        simp [disclosed, hd, small, Allowed, rank]
      simp [disclosed, hd, small, last, localEvent, early, Allowed]
    simp [disclosed, hd, small, Allowed]
  learned p honest t u x learned := by
    have hd : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    simp [disclosed, hd, localEvent] at learned
    repeat' split at learned
    all_goals contradiction
  justified p honest t e x prep := by
    have hd : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    have lt : e < n := by
      simp [disclosed, hd, localEvent] at prep
      repeat' split at prep
      all_goals simp at prep <;> omega
    exact ⟨emptyTC lt, fun _ _ impossible => by cases impossible⟩

theorem hidden (lt : k < n) : PrepareQC (disclosed n k) k (value k) := by
  refine ⟨abd, ?_⟩
  intro p hp
  obtain ⟨mem, sub⟩ := hp
  simp [abd] at sub
  simp [c] at mem
  refine ⟨2*k, ?_⟩
  rcases mem with rfl | rfl | rfl | rfl <;>
    simp_all [disclosed, atEven lt, show 2*k ≠ 2*n by omega]

/-- A and B carry no high. D supplies the exact missing vote and the high. -/
def laterTC (lt : k < n) : TimeoutCert (disclosed n k) n where
  signers := abd
  reported p := if p = 3 then some k else none
  high := some (k, value k)
  signed p hp := by
    obtain ⟨mem, sub⟩ := hp
    simp [abd] at sub
    simp [c] at mem
    refine ⟨2*n, ?_⟩
    rcases mem with rfl | rfl | rfl | rfl <;>
      simp_all [disclosed, show 2*n ≠ 2*k by omega]
  bounded _ _ := by split <;> simp [rank] <;> omega
  upper _ _ := by split <;> simp [rank]
  attained := ⟨3, by change 3 ∈ c.members ∧ abd.bitmap 3; decide, rfl⟩
  checked _ _ eq := by cases eq; exact hidden lt

/-- A verifier of the original timeout and Prepare signatures can face
any one of the n old bodies, even with an empty-high TC at every old view. -/
theorem delayedAlternative (lt : k < n) :
    (∀ v x, ¬ PrepareQC (H n false) v x) ∧
    SameHonestPrefix n (disclosed n k) ∧ HonestRules (disclosed n k) ∧
    (∀ v < n, ∃ tc : TimeoutCert (disclosed n k) v, tc.high = none) ∧
    (∃ tc : TimeoutCert (disclosed n k) n, tc.high = some (k, value k)) :=
  ⟨fun _ x => ExclusionTrace.tooFew x, samePrefix, currentRules,
    fun _ earlier => ⟨emptyTC earlier, rfl⟩, ⟨laterTC lt, rfl⟩⟩

/-- The quiet history also obeys the current rules with no statement override. -/
theorem quietRules : HonestRules (H n false) where
  signing := (ExclusionTrace.valid (n:=n) (resume:=false)).signing
  learned := (ExclusionTrace.valid (n:=n) (resume:=false)).learned
  justified p honest t e x prep := by
    have lt : e < n := by
      simp [H, localEvent] at prep
      repeat' split at prep
      all_goals simp at prep <;> omega
    exact ⟨ExclusionTrace.plain (resume:=false) lt (by simp), fun _ _ h => by cases h⟩

/-- Remove one occurrence per distinct hash. Duplicates cost slots too. -/
private theorem countDistinct (bodies : List Nat) (all : ∀ v < n, v ∈ bodies) :
    n ≤ bodies.length := by
  induction n generalizing bodies with
  | zero => omega
  | succ n ih =>
    have mem := all n (by omega)
    have less := ih (bodies.erase n) (fun v lt =>
      (List.mem_erase_of_ne (Nat.ne_of_lt lt)).mpr (all v (by omega)))
    rw [List.length_erase_of_mem mem] at less
    have := List.length_pos_of_mem mem
    omega

/-- Inventory at the common cut covers each legal earlier high that might
be disclosed in the next timeout. No assumption that all are disclosed together. -/
def Covers (n : Nat) (bodies : List Nat) : Prop :=
  ∀ h : History c, SameHonestPrefix n h → HonestRules h →
    (∀ v < n, ∃ tc : TimeoutCert h v, tc.high = none) →
    ∀ tc : TimeoutCert h n, ∀ v x, v < n → tc.high = some (v, x) →
      x.blockHash ∈ bodies

/-- A three-of-four quorum uses A or B even if D later cooperates. -/
theorem signerRequired (q : Quorum c) : ∃ p ∈ q, p < 2 := by
  by_cases ha : q.bitmap 0 = true
  · exact ⟨0, ⟨by decide, ha⟩, by decide⟩
  by_cases hb : q.bitmap 1 = true
  · exact ⟨1, ⟨by decide, hb⟩, by decide⟩
  have size := q.exactSize
  cases hc : q.bitmap 2 <;> cases hd : q.bitmap 3 <;>
    simp [Committee.q, Committee.f, c, Bool.eq_false_iff.mpr ha,
      Bool.eq_false_iff.mpr hb, hc, hd] at size

/-- Sharpness. Every old high needs coverage, and an additional foreign
old value is impossible because one original honest signer would equivocate. -/
theorem exactCoverage (bodies : List Nat) :
    Covers n bodies ↔ ∀ k < n, k ∈ bodies := by
  constructor
  · intro safe k lt
    obtain ⟨_, same, rules, old, tc, high⟩ := delayedAlternative lt
    exact safe _ same rules old tc k (value k) lt high
  · intro all h same rules _ tc v x lt high
    obtain ⟨q, votes⟩ := tc.checked v x high
    obtain ⟨p, hp, small⟩ := signerRequired q
    obtain ⟨t, vote⟩ := votes p hp
    have honest : c.Honest p := by simp [Committee.Honest, c]; omega
    have earlier : h.events p (2*v) = .prepare v (value v) := by
      rw [same p honest _ (by omega)]
      simp [H, show p < 3 by omega, atEven lt, small]
    rw [prepareUnique (rules.signing p honest) vote earlier]
    exact all v lt

theorem necessary (bodies : List Nat) (safe : Covers n bodies) : n ≤ bodies.length :=
  countDistinct bodies ((exactCoverage _).mp safe)

theorem sufficientForOldHighs (n : Nat) : Covers n (List.range n) :=
  (exactCoverage _).mpr (fun _ lt => List.mem_range.mpr lt)

/-- Across all three honest stores, even allowing arbitrary redistribution.
The byte statement uses the stated lower bound per complete record. -/
theorem aggregate {a b c' : List Nat} {recordBytes budget : Nat}
    (safe : Covers n (a ++ b ++ c'))
    (charge : (a.length + b.length + c'.length) * recordBytes ≤ budget) :
    n ≤ a.length + b.length + c'.length ∧ n * recordBytes ≤ budget := by
  have size := necessary _ safe
  simp only [List.length_append] at size
  exact ⟨size, Nat.le_trans (Nat.mul_le_mul_right _ size) charge⟩

/-- In particular no fixed combined whole-body slot bound covers all prefixes. -/
theorem finiteLimit (capacity : Nat) (bodies : List Nat) (fits : bodies.length ≤ capacity) :
    ¬ Covers (capacity+1) bodies := by
  intro h
  have := necessary _ h
  omega

/-- With less space, exhibit an actual possible high missing from that inventory. -/
theorem missing (bodies : List Nat) (small : bodies.length < n) :
    ∃ k < n, k ∉ bodies ∧ SameHonestPrefix n (disclosed n k) ∧
      HonestRules (disclosed n k) ∧
      ∃ tc : TimeoutCert (disclosed n k) n, tc.high = some (k, value k) := by
  have hole : ∃ k < n, k ∉ bodies := by
    apply Classical.byContradiction
    intro absent
    have all : ∀ k < n, k ∈ bodies := by
      intro k lt
      apply Classical.byContradiction
      intro lost
      exact absent ⟨k, lt, lost⟩
    have := countDistinct bodies all
    omega
  obtain ⟨k, lt, lost⟩ := hole
  exact ⟨k, lt, lost, samePrefix, currentRules, laterTC lt, rfl⟩

/-- Current driver restriction, stronger than aggregate coverage. A or B
tracks each published signature. No checked lock exists in the quiet history.
Assume intact stores keep signed bodies until a permitted release or apply. -/
theorem signerSlots (small : p < 2) (d : Decision) (bodies : List Nat)
    (checked : LockChecked (H n false) d)
    (tracked : ∀ t v x, (H n false).events p t = .prepare v x → Tracked d v x)
    (intact : ∀ b s, d.signed b = some s → releasable d b = false → b ∈ bodies) :
    n ≤ bodies.length := by
  apply countDistinct
  intro v lt
  have prep : (H n false).events p (2*v) = .prepare v (value v) := by
    simp [H, show p < 3 by omega, atEven lt, small]
  obtain ⟨s, signed, _⟩ := tracked _ _ _ prep
  refine intact _ s signed ?_
  cases h : releasable d (value v).blockHash with
  | false => exact h
  | true =>
    obtain ⟨w, x, lock, _, _⟩ := releaseNeedsHigherLock h signed
    exact (ExclusionTrace.tooFew x (checked w x lock)).elim

/-- No checked release permits another fresh slot once the share is full. -/
theorem fullSigner (small : p < 2) (d : Decision) (bodies : List Nat)
    (checked : LockChecked (H 4090 false) d)
    (tracked : ∀ t v x, (H 4090 false).events p t = .prepare v x → Tracked d v x)
    (intact : ∀ b s, d.signed b = some s → releasable d b = false → b ∈ bodies) :
    ¬ bodies.length < 4096 - 6 := by
  exact Nat.not_lt_of_ge (signerSlots small d bodies checked tracked intact)

/-- A fresh candidate requires at least one of the two signers to have a
fresh slot. The reserved certified slots do not satisfy this premise. -/
theorem noFreshQuorum (canAdmit : Nat → Prop) (full : ∀ p < 2, ¬ canAdmit p) :
    ¬ ∃ q : Quorum c, ∀ p ∈ q, canAdmit p := by
  rintro ⟨q, all⟩
  obtain ⟨p, member, small⟩ := signerRequired q
  exact full p small (all p member)

/-- Join the driver refusal to the quiet prefix. No stored signatures can
certify an earlier attempt; no exact quorum has fresh entry space. -/
theorem blocked (decisions : Nat → Decision) (stores : Nat → List Nat)
    (checked : ∀ p < 2, LockChecked (H 4090 false) (decisions p))
    (tracked : ∀ p < 2, ∀ t v x, (H 4090 false).events p t = .prepare v x →
      Tracked (decisions p) v x)
    (intact : ∀ p < 2, ∀ b s, (decisions p).signed b = some s →
      releasable (decisions p) b = false → b ∈ stores p) :
    HonestRules (H 4090 false) ∧
    (∀ v x, ¬ PrepareQC (H 4090 false) v x) ∧
    ¬ ∃ q : Quorum c, ∀ p ∈ q, (stores p).length < 4096 - 6 := by
  refine ⟨quietRules, fun _ x => ExclusionTrace.tooFew x, noFreshQuorum _ ?_⟩
  intro p hp
  exact fullSigner hp _ _ (checked p hp) (tracked p hp) (intact p hp)

end Sumeragi.RetentionLowerBound
