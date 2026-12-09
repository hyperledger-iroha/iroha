import ParliamentUpgrade.ParliamentBallot

/-! Public deliberation may reject early when no finding root can still reach quorum.
Each endorsement is a distinct seated member's immutable choice. Roots here range over
valid nonzero digests, represented by natural-number identities. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::fn quorum_unreachable(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub(super) fn decide(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn endorse_public_finding(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::fn record_absence(

namespace ParliamentUpgrade.Parliament

private def strongestCount (votes : List Nat) : List Nat → Nat
  | [] => 0
  | r :: rs => max (votes.count r) (strongestCount votes rs)

private theorem strongest_upper (votes : List Nat) {roots : List Nat} {r : Nat}
    (mem : r ∈ roots) : votes.count r ≤ strongestCount votes roots := by
  induction roots with
  | nil => simp at mem
  | cons head rest ih =>
    rcases List.mem_cons.mp mem with rfl | h
    · exact Nat.le_max_left _ _
    · exact Nat.le_trans (ih h) (Nat.le_max_right _ _)

private theorem strongest_attained (votes roots : List Nat) :
    ∃ r, strongestCount votes roots ≤ votes.count r := by
  induction roots with
  | nil => exact ⟨0, Nat.zero_le _⟩
  | cons head rest ih =>
    obtain ⟨r, hr⟩ := ih
    by_cases lead : strongestCount votes rest ≤ votes.count head
    · exact ⟨head, by simp [strongestCount, lead]⟩
    · exact ⟨r, by simp only [strongestCount]; omega⟩

/-- In a reachable finding record `excluded` and the single-use endorsers are disjoint
subsets of the original seats. Nat subtraction matches the saturating Rust operations. -/
def findingUnreachable (seats excluded : Nat) (votes : List Nat) : Bool :=
  decide (strongestCount votes votes + (seats - excluded - votes.length) < quorum seats)

/-- The early rejection is both sound and complete, over *all* future allocations of
the seats still free to endorse, including a proposal no member has yet endorsed. -/
theorem unreachable_iff_no_completion (seats excluded : Nat) (votes : List Nat) :
    findingUnreachable seats excluded votes = true ↔
      ∀ (more : List Nat), more.length ≤ seats - excluded - votes.length →
        ∀ root, (votes ++ more).count root < quorum seats := by
  unfold findingUnreachable
  rw [decide_eq_true_eq]
  constructor
  · intro dead more cap r
    have bound : votes.count r ≤ strongestCount votes votes := by
      by_cases h : r ∈ votes
      · exact strongest_upper votes h
      · simp [List.count_eq_zero_of_not_mem h]
    have add := List.count_le_length (a := r) (l := more)
    rw [List.count_append]
    omega
  · intro dead
    obtain ⟨r, lead⟩ := strongest_attained votes votes
    have h := dead (List.replicate (seats - excluded - votes.length) r) (by simp) r
    simp [List.count_append] at h
    omega

private theorem distinct_counts {a b : Nat} (diff : a ≠ b) (votes : List Nat) :
    votes.count a + votes.count b ≤ votes.length := by
  induction votes with
  | nil => simp
  | cons head rest ih =>
    by_cases ha : head = a <;> by_cases hb : head = b <;>
      simp_all <;> omega

/-- Two different roots cannot simultaneously claim a valid quorum on a sealed
nonempty roster, even if every outstanding seat eventually endorses. -/
theorem finding_quorum_unique {seats : Nat} {votes : List Nat} {a b : Nat}
    (nonempty : 0 < seats) (seated : votes.length ≤ seats)
    (qa : quorum seats ≤ votes.count a) (qb : quorum seats ≤ votes.count b) : a = b := by
  by_cases same : a = b
  · exact same
  · have cap := distinct_counts same votes
    have ha := (quorum_le_iff ..).mp qa
    have hb := (quorum_le_iff ..).mp qb
    omega

end ParliamentUpgrade.Parliament
