import Sumeragi.Committee

/-! Causal provenance of view synchronization and timeout joins (§§6.6–6.7, 6.11–6.12,
7.4, 8.2 L1). A history index counts original events in causal order, independently
of wall-clock resolution. A retransmitted timeout refers to its original signature. -/

namespace Sumeragi.Synchronization

structure History where
  entered (member view event : Nat) : Prop
  timedOut (member view event : Nat) : Prop
  learnedTC (member tcView event : Nat) : Prop
  learnedPrepareQC (member qcView event : Nat) : Prop
  expired (member view event : Nat) : Prop
  provenFault (member view event : Nat) : Prop

/-- The f+1-th largest timeout view is at least w only if more than f distinct
committee signers previously signed an authenticated timeout at view ≥ w. -/
structure Joined (c : Committee) (h : History) (view event : Nat) where
  bitmap : Nat → Bool
  threshold : c.f < c.members.countP bitmap
  reports : ∀ p ∈ c.members, bitmap p = true →
    ∃ v t, view ≤ v ∧ t < event ∧ h.timedOut p v t

/-- An f+1 join always has a causal predecessor at an honest signer. -/
theorem Joined.priorHonest {c h v t} (j : Joined c h v t) :
    ∃ p w u, c.Honest p ∧ v ≤ w ∧ u < t ∧ h.timedOut p w u := by
  classical
  suffices ∃ p, p ∈ c.members ∧ j.bitmap p = true ∧ c.Honest p by
    obtain ⟨p, mem, bit, honest⟩ := this
    obtain ⟨w, u, high, early, report⟩ := j.reports p mem bit
    exact ⟨p, w, u, honest, high, early, report⟩
  apply Classical.byContradiction
  intro none
  have allBad : ∀ p ∈ c.members, j.bitmap p = true → c.faulty p = true := by
    intro p mem signed
    cases hp : c.faulty p with
    | true => rfl
    | false => exact False.elim (none ⟨p, mem, signed, hp⟩)
  have small := List.countP_mono_left allBad
  have threshold := j.threshold
  have faults := c.faultBound
  unfold Committee.f at threshold
  omega

/-- The independently verifiable certificate that can synchronize another validator
to view w. A PrepareQC advances to its own view; a TC advances to its successor. -/
def Certificate (h : History) (p v i : Nat) :=
  h.learnedPrepareQC p v i ∨ ∃ prev, v = prev + 1 ∧ h.learnedTC p prev i

/-- Causes of honest reducer events. Restoring an already signed view can refer to
its original entry; a newly installed QC or TC can directly justify an entry. -/
structure Rules (c : Committee) (h : History) : Prop where
  entry : ∀ {p v i}, c.Honest p → h.entered p v i → v = 0 ∨ Certificate h p v i ∨
    (∃ prior < i, h.entered p v prior) ∨ Nonempty (Joined c h v i)
  ownTimeout : ∀ {p v i}, c.Honest p → h.timedOut p v i → ∃ e ≤ i, h.entered p v e
  timeoutCause : ∀ {p v i}, c.Honest p → h.timedOut p v i →
    h.expired p v i ∨ h.provenFault p v i ∨ Nonempty (Joined c h v i)

/-- Even across arbitrarily many joins and record restores, every positive honest view
entry traces to an honest receipt of a TC or PrepareQC sufficient for at least that view. -/
theorem entryOrigin {c h} (rules : Rules c h) {p v i}
    (honest : c.Honest p) (entry : h.entered p v i) (positive : 0 < v) :
    ∃ j w e, c.Honest j ∧ v ≤ w ∧ e ≤ i ∧ Certificate h j w e := by
  induction i using Nat.strongRecOn generalizing p v with
  | ind i ih =>
    rcases rules.entry honest entry with zero | cert | ⟨prior, lt, restored⟩ | ⟨joined⟩
    · omega
    · exact ⟨p, v, i, honest, Nat.le_refl _, Nat.le_refl _, cert⟩
    · obtain ⟨j, w, e, hj, hv, he, cert⟩ := ih prior lt honest restored positive
      exact ⟨j, w, e, hj, hv, by omega, cert⟩
    · obtain ⟨j, w, earlier, hj, hv, he, timeout⟩ := (Classical.choice joined).priorHonest
      obtain ⟨k, hk, entered⟩ := rules.ownTimeout hj timeout
      obtain ⟨j', w', e, hj', hv', he', cert⟩ := ih k (by omega) hj entered (by omega)
      exact ⟨j', w', e, hj', by omega, by omega, cert⟩

/-- The first honest timeout at or above a view threshold cannot be caused solely
by joins. It descends to an actual honest deadline or signed defect/equivocation/
deterministic invalidity. -/
theorem timeoutOrigin {c h} (rules : Rules c h) {p v i}
    (honest : c.Honest p) (timeout : h.timedOut p v i) :
    ∃ j w e, c.Honest j ∧ v ≤ w ∧ e ≤ i ∧ (h.expired j w e ∨ h.provenFault j w e) := by
  induction i using Nat.strongRecOn generalizing p v with
  | ind i ih =>
    rcases rules.timeoutCause honest timeout with expired | defect | ⟨joined⟩
    · exact ⟨p, v, i, honest, Nat.le_refl _, Nat.le_refl _, Or.inl expired⟩
    · exact ⟨p, v, i, honest, Nat.le_refl _, Nat.le_refl _, Or.inr defect⟩
    · obtain ⟨j, w, e, hj, hv, he, past⟩ := (Classical.choice joined).priorHonest
      obtain ⟨origin, w', e', ho, hview, htime, cause⟩ := ih e he hj past
      exact ⟨origin, w', e', ho, by omega, by omega, cause⟩

/-- In a fresh honest-led window, exclude preexisting high deadlines/defects and
ones occurring before the earliest deadline. Faulty-signer traffic alone then cannot
close any honest voter's timeout fence at or above the window's view. -/
theorem noPrematureJoin {c h} (rules : Rules c h) {target cut : Nat}
    (fresh : ∀ j w e, c.Honest j → target ≤ w → e ≤ cut →
      ¬ h.expired j w e ∧ ¬ h.provenFault j w e)
    {p v i} (honest : c.Honest p) (high : target ≤ v) (before : i ≤ cut) :
    ¬ h.timedOut p v i := by
  intro timeout
  obtain ⟨j, w, e, hj, hv, he, cause⟩ := timeoutOrigin rules honest timeout
  obtain ⟨timer, proof⟩ := fresh j w e hj (by omega) (by omega)
  exact cause.elim timer proof

/-- At an arbitrary cut, the historical holder of the originating certificate might
no longer be available. The custody premise below explicitly supplies a live holder
of the same or a newer certificate for Status propagation. -/
structure Status (online : Nat → Prop) (interval delay : Nat) where
  holds (member view time : Nat) : Prop
  sent (member view time : Nat) : Prop
  received (member view time : Nat) : Prop
  reached (member view time : Nat) : Prop
  decided (member time : Nat) : Prop
  /-- Unsettled, live custody is advertised within the rebroadcast interval.
  A newer lock/TC may replace the originally held one. -/
  broadcast : ∀ {p v now}, online p → holds p v now →
    ∃ w t, v ≤ w ∧ now ≤ t ∧ t ≤ now + interval ∧ sent p w t
  /-- Honest delivery includes intake of a usable Status after rate limiting. -/
  deliver : ∀ {p w t}, online p → sent p w t → ∀ j, online j →
    ∃ arrival, t ≤ arrival ∧ arrival ≤ t + delay ∧
      (received j w arrival ∨ decided j arrival)
  advance : ∀ {p v t}, online p → received p v t →
    (∃ w, v ≤ w ∧ reached p w t) ∨ decided p t

/-- From an unsynchronized cut, all running honest members reach at least the
target view or observe a commit within one processed Status interval plus delay,
provided the positive-view causal origin still has a live certified successor.
This provides a lower bound on reached views, not a common interval of open voting. -/
theorem catchUpToView {c h online interval delay} (rules : Rules c h)
    (status : Status online interval delay) {p v i now} (honest : c.Honest p)
    (entry : h.entered p v i) (positive : 0 < v)
    (retained : ∀ j w e, c.Honest j → v ≤ w → e ≤ i → Certificate h j w e →
      ∃ k u, online k ∧ w ≤ u ∧ status.holds k u now)
    {j} (running : online j) :
    ∃ t, now ≤ t ∧ t ≤ now + interval + delay ∧
      ((∃ w, v ≤ w ∧ status.reached j w t) ∨ status.decided j t) := by
  obtain ⟨origin, w, e, ho, hv, he, cert⟩ := entryOrigin rules honest entry positive
  obtain ⟨holder, u, hh, hu, held⟩ := retained origin w e ho hv he cert
  obtain ⟨w', t, hview, lo, hi, message⟩ := status.broadcast hh held
  obtain ⟨arrival, sendLo, sendHi, outcome⟩ := status.deliver hh message j running
  refine ⟨arrival, by omega, by omega, ?_⟩
  rcases outcome with received | done
  · rcases status.advance running received with ⟨w'', latest, reached⟩ | done
    · exact Or.inl ⟨w'', by omega, reached⟩
    · exact Or.inr done
  · exact Or.inr done

end Sumeragi.Synchronization
