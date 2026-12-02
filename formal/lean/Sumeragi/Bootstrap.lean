import Sumeragi.Liveness

/-! From a finite, possibly unsynchronized post-GST cut to a fresh view (§8.2 L1–L2).
Local view samples may start arbitrarily far apart. The selected q signers run at this
height with monotone view floors until a CommitQC is known. A live holder must retain
usable certified evidence for an advanced floor and serve it by Status. A restart that
loses this custody or interrupts the selected quorum needs a new cut. -/

namespace Sumeragi.Bootstrap
open Liveness

/-- Advance one member by aggregating timeouts, then allow a Status round to
communicate its certified floor to every selected signer. -/
def crossBy (b : Budget) := b.timeoutBy + b.wire + b.localWork + b.status + b.localWork
def stepBy (b : Budget) (interval delay : Nat) := crossBy b + interval + delay

/-- Projection of the concrete cut to the per-view progress trace. Beyond the frontier
an `enter` event marks the *first* arrival of a quorum member at a new global view.
The Liveness.Run contract separately specifies the ensuing common voting interval.
Hidden pre-cut high TCs/PQCs and timeout fences must lie below the fresh frontier. -/
structure Cut {c : Committee} (q : Quorum c) (online : Nat → Prop) (b : Budget) (r : Trace)
    (start frontier interval delay : Nat) where
  view (p time : Nat) : Nat
  bounded : ∀ p, p ∈ q → view p start ≤ frontier
  monotone : ∀ {p t u}, p ∈ q → start ≤ t → t ≤ u → ¬ Decided r online u → view p t ≤ view p u
  /-- The current height's deadline is finite even if this view began before the cut.
  If the participant is still here after the full window it sent its timeout. -/
  expire : ∀ {p t v}, p ∈ q → start ≤ t → view p t = v → view p (t + crossBy b) = v →
    ¬ Decided r online (t + crossBy b) → By r (t + b.timeoutBy) (.sendTimeout p v)
  collect : ∀ {j v t}, j ∈ q → start ≤ t → view j t = v → view j (t + crossBy b) = v →
    ¬ Decided r online (t + crossBy b) →
    (∀ p, p ∈ q → By r (t + b.timeoutBy + b.wire) (.receiveTimeout j p v)) →
    By r (t + b.timeoutBy + b.wire + b.localWork) (.tc j v)
  /-- Allow the bounded dispatch/Status and local handling interval when sampling
  the installed view after the TC was formed or received. -/
  handleTC : ∀ {j v t}, j ∈ q → start ≤ t → By r t (.tc j v) →
    ¬ Decided r online (t + b.status + b.localWork) → v + 1 ≤ view j (t + b.status + b.localWork)
  status : Synchronization.Status (fun p => p ∈ q) interval delay
  /-- A member could have joined using only timeout reports. The retained certificate
  may reside at a different live member (see Synchronization.entryOrigin). -/
  custody : ∀ {p t}, p ∈ q → start ≤ t → 0 < view p t → ¬ Decided r online t →
    ∃ j w, j ∈ q ∧ view p t ≤ w ∧ status.holds j w t
  observed : ∀ {p w t}, p ∈ q → status.reached p w t → w ≤ view p t
  decided : ∀ {p t}, p ∈ q → status.decided p t → Decided r online t
  markFirst : ∀ {p t}, p ∈ q → start < t → frontier < view p t →
    (∀ k, k ∈ q → ∀ u, start ≤ u → u < t → view k u < view p t) →
    r t (.enter (view p t))

variable {c : Committee} {q : Quorum c} {online : Nat → Prop} {leader work clock b r}
  {start frontier interval delay : Nat}
  (run : Liveness.Run q online leader work clock b r)
  (cut : Cut q online b r start frontier interval delay)
include run cut

/-- Either there is a CommitQC, or every member above a common lower bound advances
that lower bound by one within a finite timeout and Status window. -/
theorem liftFloor {t v} (after : start ≤ t) (floor : ∀ p, p ∈ q → v ≤ cut.view p t) :
    Decided r online (t + stepBy b interval delay) ∨
    ∀ p, p ∈ q → v + 1 ≤ cut.view p (t + stepBy b interval delay) := by
  classical
  apply Classical.or_iff_not_imp_left.mpr
  intro pending
  let mid := t + crossBy b
  have midLe : mid ≤ t + stepBy b interval delay := by simp [mid, stepBy, Nat.add_assoc]
  have unresolved : ¬ Decided r online mid := fun d => pending (d.later midLe)
  have nowLe : t ≤ mid := by simp [mid]
  have crossing : ∃ p, p ∈ q ∧ v < cut.view p mid := by
    apply Classical.byContradiction
    intro noCross
    have fixed (p) (hp : p ∈ q) : cut.view p t = v ∧ cut.view p mid = v := by
      have lo := floor p hp
      have hi : ¬ v < cut.view p mid := fun high => noCross ⟨p, hp, high⟩
      have grows := cut.monotone hp after nowLe unresolved
      omega
    obtain ⟨j, hj, _⟩ := q.honestSigner
    have timeouts (p) (hp : p ∈ q) := cut.expire hp after (fixed p hp).1 (fixed p hp).2 unresolved
    have tc := cut.collect hj after (fixed j hj).1 (fixed j hj).2 unresolved
      (fun p hp => run.timeoutDelivery hp hj (timeouts p hp))
    have endAt : t + b.timeoutBy + b.wire + b.localWork + b.status + b.localWork = mid := by
      simp [mid, crossBy, Nat.add_assoc]
    have advance := cut.handleTC hj (Nat.le_trans after (by omega)) tc (endAt ▸ unresolved)
    rw [endAt] at advance
    exact noCross ⟨j, hj, advance⟩
  obtain ⟨p, hp, high⟩ := crossing
  obtain ⟨holder, w, hh, heldHigh, held⟩ := cut.custody hp (Nat.le_trans after nowLe) (by omega) unresolved
  obtain ⟨newView, sentAt, carried, sendLo, sendHi, msg⟩ := cut.status.broadcast hh held
  intro j hj
  obtain ⟨atTime, lo, hi, received | settled⟩ := cut.status.deliver hh msg j hj
  · obtain ⟨actual, newer, atFloor⟩ | settled := cut.status.advance hj received
    · have eq : mid + interval + delay = t + stepBy b interval delay := by
        simp [mid, stepBy, Nat.add_assoc]
      have observe := cut.observed hj atFloor
      have grows := cut.monotone hj (by omega : start ≤ atTime)
        (by omega : atTime ≤ t + stepBy b interval delay) pending
      omega
    · exact False.elim (pending ((cut.decided hj settled).later (by
        dsimp [mid, stepBy] at *; omega)))
  · exact False.elim (pending ((cut.decided hj settled).later (by dsimp [mid, stepBy] at *; omega)))

/-- Finite induction across the initial view spread; intermediate views may be
skipped at some or all members. -/
theorem reachFloor {initial} (floor : ∀ p, p ∈ q → initial ≤ cut.view p start) (k : Nat) :
    Decided r online (start + k * stepBy b interval delay) ∨
    ∀ p, p ∈ q → initial+k ≤ cut.view p (start + k * stepBy b interval delay) := by
  induction k with
  | zero => exact Or.inr (by simpa using floor)
  | succ k ih =>
    have next : start + (k+1)*stepBy b interval delay =
        start + k*stepBy b interval delay + stepBy b interval delay := by
      simp [Nat.add_mul, Nat.add_assoc]
    rw [next]
    obtain d | lower := ih
    · exact Or.inl (d.later (by omega))
    · exact liftFloor run cut (by omega) lower

omit run cut in
private theorem firstSatisfying {P : Nat → Prop} (any : ∃ n, P n) :
    ∃ n, P n ∧ ∀ u < n, ¬ P u := by
  classical
  obtain ⟨n, hn⟩ := any
  induction n using Nat.strongRecOn with
  | ind n ih =>
    by_cases earlier : ∃ u < n, P u
    · obtain ⟨u, lt, hu⟩ := earlier
      exact ih u lt hu
    · exact ⟨n, hn, fun u lt hu => earlier ⟨u, lt, hu⟩⟩

/-- Find the first sampled crossing of the pre-cut frontier. A jump beyond frontier+1
also yields a fresh event at the actual attained view. -/
theorem firstFresh {initial} (floor : ∀ p, p ∈ q → initial ≤ cut.view p start) :
    let deadline := start + (frontier+1-initial) * stepBy b interval delay
    Decided r online deadline ∨ ∃ t w, start < t ∧ t ≤ deadline ∧ frontier < w ∧ r t (.enter w) := by
  dsimp only
  let k := frontier+1-initial
  let endAt := start + k * stepBy b interval delay
  obtain d | crossed := reachFloor run cut floor k
  · exact Or.inl d
  · apply Or.inr
    obtain ⟨p, hp, _⟩ := q.honestSigner
    have hi : initial + k ≤ cut.view p endAt := crossed p hp
    have growth : frontier + 1 ≤ initial + k := by
      dsimp [k]
      omega
    have witness : ∃ n, start ≤ n ∧ n ≤ endAt ∧ ∃ j, j ∈ q ∧ frontier < cut.view j n :=
      ⟨endAt, by simp [endAt], Nat.le_refl _, p, hp, by omega⟩
    obtain ⟨n, ⟨lo, hiTime, j, hj, fresh⟩, earliest⟩ := firstSatisfying witness
    have strictly : start < n := by
      have bounded := cut.bounded j hj
      by_cases eq : n = start
      · subst n; omega
      · omega
    refine ⟨n, cut.view j n, strictly, hiTime, fresh, cut.markFirst hj strictly fresh ?_⟩
    intro other ho u startLe prior
    have small : ¬ frontier < cut.view other u :=
      fun high => earliest u prior ⟨startLe, by omega, other, ho, high⟩
    omega

omit run in
/-- End-to-end bounded progress from an arbitrary finite post-GST cut, conditional
on the local cutoff/Status/reducer contracts and the timed good-view response rules.
No premise asserts that there is a fresh future view or a future CommitQC. -/
theorem height_progress_from_cut (rotation : Rotation c)
    (execution : Liveness.Run q online rotation.leader work clock b r)
    {initial} (floor : ∀ p, p ∈ q → initial ≤ cut.view p start)
    (load : ∀ w, b.depth ≤ w → rotation.leader w ∈ q → work w) :
    ∀ p, online p → ∃ w x, By r
      (start + (frontier+1-initial) * stepBy b interval delay +
       (b.depth-(frontier+1)+c.f) * b.nextBy + b.decisionBy + b.status + b.localWork)
      (.committed p w x) := by
  intro p hp
  rcases firstFresh execution cut floor with d | ⟨t, v, _, timeLe, high, entered⟩
  · obtain ⟨w, x, done⟩ := all_commit execution d p hp
    exact ⟨w, x, done.later (by omega)⟩
  · obtain ⟨w, x, done⟩ := height_progress rotation execution entered load p hp
    have cost := Nat.mul_le_mul_right b.nextBy
      (show b.depth - v + c.f ≤ b.depth - (frontier+1) + c.f by omega)
    exact ⟨w, x, done.later (by omega)⟩

end Sumeragi.Bootstrap
