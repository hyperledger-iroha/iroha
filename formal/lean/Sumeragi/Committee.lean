import Std

/-! Fixed-height committee and certificate arithmetic (Sumeragi §§1, 3.4).
Validator identities stand for distinct authenticated consensus keys. A signer bitmap
selects positions of the canonical committee, so duplicate votes cannot add weight. -/

namespace Sumeragi

structure Committee where
  members : List Nat
  unique : members.Nodup
  nonempty : 0 < members.length
  faulty : Nat → Bool
  faultBound : members.countP faulty ≤ (members.length - 1) / 3

def Committee.f (c : Committee) := (c.members.length - 1) / 3
def Committee.q (c : Committee) := c.members.length - c.f
def Committee.Honest (c : Committee) (p : Nat) : Prop := c.faulty p = false

structure Quorum (c : Committee) where
  bitmap : Nat → Bool
  exactSize : c.members.countP bitmap = c.q

instance {c : Committee} : Membership Nat (Quorum c) :=
  ⟨fun q p => p ∈ c.members ∧ q.bitmap p = true⟩

private theorem sum_le_length_add_overlap (l : List Nat) (a b : Nat → Bool) :
    l.countP a + l.countP b ≤ l.length + l.countP (fun p => a p && b p) := by
  induction l with
  | nil => simp
  | cons x xs ih =>
    cases ha : a x <;> cases hb : b x <;>
      simp [ha, hb] at * <;> omega

/-- A quorum and any bitmap containing at least `2f+1` committee members
share an honest key. R2 echo sets use this threshold even when n differs from 3f+1. -/
theorem Quorum.honestOverlap {c : Committee} (q : Quorum c) (bitmap : Nat → Bool)
    (enough : 2 * c.f + 1 ≤ c.members.countP bitmap) :
    ∃ p, p ∈ q ∧ bitmap p = true ∧ c.Honest p := by
  classical
  apply Classical.byContradiction
  intro none
  have onlyFaulty : ∀ p ∈ c.members, (q.bitmap p && bitmap p) = true → c.faulty p = true := by
    intro p member both
    obtain ⟨ha, hb⟩ := Bool.and_eq_true_iff.mp both
    cases hf : c.faulty p with
    | true => rfl
    | false => exact False.elim (none ⟨p, ⟨member, ha⟩, hb, hf⟩)
  have h := sum_le_length_add_overlap c.members q.bitmap bitmap
  rw [q.exactSize] at h
  have hm := List.countP_mono_left onlyFaulty
  have hf := c.faultBound
  have hn := c.nonempty
  unfold Committee.q Committee.f at *
  omega

/-- Two exact signer sets contain a common honest key, also for development
committees with a size other than 3f+1. -/
theorem Quorum.honestIntersection {c : Committee} (a b : Quorum c) :
    ∃ p, p ∈ a ∧ p ∈ b ∧ c.Honest p := by
  have enough : 2 * c.f + 1 ≤ c.members.countP b.bitmap := by
    rw [b.exactSize]
    have := c.nonempty
    unfold Committee.q Committee.f
    omega
  obtain ⟨p, ha, hb, honest⟩ := a.honestOverlap b.bitmap enough
  exact ⟨p, ha, ⟨ha.1, hb⟩, honest⟩

theorem Quorum.honestSigner {c : Committee} (q : Quorum c) : ∃ p, p ∈ q ∧ c.Honest p := by
  obtain ⟨p, mem, _, honest⟩ := q.honestIntersection q
  exact ⟨p, mem, honest⟩

end Sumeragi
