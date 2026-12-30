import Iroha.Isi.Asset.FeeClock

/-! Postcondition of the first successful retail projection. -/
namespace Iroha.Isi.Asset.Maintenance

set_option maxHeartbeats 50000
attribute [local irreducible] bounds integrate monthCharge


private theorem integrate_fields (w u : Wallet) (t : Nat) (h : integrate w t = .ok u) :
    u.last = t ∧ u.stop = w.stop ∧ u.account = w.account := by
  unfold integrate at h
  simp only [Bind.bind, Except.bind, check, Pure.pure, Except.pure] at h
  split at h <;> simp_all
  split at h
  · cases h; exact ⟨rfl,rfl,rfl⟩
  · split at h <;> simp_all
    split at h <;> simp_all
    cases h; exact ⟨rfl,rfl,rfl⟩

private theorem monthCharge_fields (ps : List Policy) (w u : Wallet) (t : Nat) (av : Bool)
    (rs : List Receipt) (h : monthCharge ps w t av = .ok (u,rs)) :
    u.last = w.last ∧ u.account = w.account := by
  unfold monthCharge at h
  simp only [Bind.bind, Except.bind, Pure.pure, Except.pure] at h
  split at h
  · cases h; exact ⟨rfl,rfl⟩
  · split at h
    · cases h
    · split at h
      · cases h
      · cases h; exact ⟨rfl,rfl⟩

def CalendarAt (now : Nat) := ∀ start stop, bounds now = .ok (start,stop) → now < stop

private theorem finish_fields (calendar : Nat → Except Err (Nat × Nat)) (now to : Nat) (w : Wallet) (rs : List Receipt) (step : MonthStep)
    (cal : ∀ a b, calendar now = .ok (a,b) → now < b) (ht : w.last = to) (h : finishMonthUsing calendar now to w rs = .ok step) :
    step.wallet.account = w.account ∧ (step.done → Current step.wallet now) := by
  cases hb : calendar to with
  | error e => simp [finishMonthUsing,hb,Bind.bind,Except.bind] at h
  | ok b =>
    obtain ⟨start,stop⟩ := b
    by_cases hc : w.closed.isSome
    · cases he : calendar now with
      | error e => simp [finishMonthUsing,hb,hc,he,Bind.bind,Except.bind] at h
      | ok b =>
        obtain ⟨a,b⟩ := b
        simp [finishMonthUsing,hb,hc,he,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
        subst step
        exact ⟨rfl,fun _ => ⟨rfl,cal _ _ he⟩⟩
    · simp [finishMonthUsing,hb,hc,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
      subst step
      refine ⟨rfl,?_⟩
      intro hdone
      have same : now = to := beq_iff_eq.mp hdone
      exact ⟨ht.trans same.symm,cal start stop ((congrArg calendar same).trans hb)⟩

private theorem step_fields (ps : List Policy) (now : Nat) (av : Bool) (w : Wallet)
    (s : MonthStep) (cal : CalendarAt now) (h : stepMonth ps now av w = .ok s) :
    s.wallet.account = w.account ∧ (s.done → Current s.wallet now) := by
  let to := min now w.stop
  cases hi : integrate w to with
  | error e =>
    change integrate w (min now w.stop) = .error e at hi
    simp [stepMonth,hi,Bind.bind,Except.bind] at h
  | ok i =>
    obtain ⟨hl,hs,ha⟩ := integrate_fields _ _ _ hi
    change integrate w (min now w.stop) = .ok i at hi
    by_cases early : min now w.stop < i.stop
    · simp [stepMonth,hi,early,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
      subst s
      have same : min now w.stop = now := by rw [hs] at early; omega
      exact ⟨ha,fun _ => ⟨hl.trans same, by rwa [← same]⟩⟩
    · cases hm : monthCharge ps i (min now w.stop) av with
      | error e => simp [stepMonth,hi,early,hm,Bind.bind,Except.bind] at h
      | ok mr =>
        obtain ⟨m,rs⟩ := mr
        simp [stepMonth,hi,early,hm,Bind.bind,Except.bind] at h
        obtain ⟨hml,hma⟩ := monthCharge_fields _ _ _ _ _ _ hm
        obtain ⟨a,b⟩ := finish_fields bounds _ _ _ _ _ cal (hml.trans hl) h
        exact ⟨a.trans (hma.trans ha),b⟩

theorem projectLoop_current (ps : List Policy) (now : Nat) (av : Bool) (cal : CalendarAt now)
    (fuel : Nat) (w u : Wallet) (rs : List Receipt) (h : projectLoop ps now av fuel w = .ok (u,rs)) :
    Current u now ∧ u.account = w.account := by
  induction fuel generalizing w u rs with
  | zero => cases h
  | succ n ih =>
    rw [projectLoop] at h
    cases hs : stepMonth ps now av w with
    | error e => simp [hs,Bind.bind,Except.bind] at h
    | ok s =>
      obtain ⟨ha,hc⟩ := step_fields _ _ _ _ _ cal hs
      cases hd : s.done with
      | true =>
        simp [hs,hd,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
        obtain ⟨rfl,rfl⟩ := h
        exact ⟨hc hd,ha⟩
      | false =>
        cases hr : projectLoop ps now av n s.wallet with
        | error e => simp [hs,hd,hr,Bind.bind,Except.bind] at h
        | ok rr =>
          obtain ⟨v,rest⟩ := rr
          simp [hs,hd,hr,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
          obtain ⟨rfl,rfl⟩ := h
          obtain ⟨c,a⟩ := ih _ _ _ hr
          exact ⟨c,a.trans ha⟩

theorem project_establishes_current (ps : List Policy) (w u : Wallet) (now : Nat) (av : Bool)
    (rs : List Receipt)
    (ok : project ps w now av = .ok (u,rs)) : Current u now ∧ u.account = w.account := by
  have calendar : CalendarAt now := bounds_exclusive now
  unfold project at ok
  simp only [check,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
  split at ok <;> simp_all
  split at ok
  · split at ok
    · cases ok
    · exact projectLoop_current _ _ _ calendar _ _ _ _ ok
  · exact projectLoop_current _ _ _ calendar _ _ _ _ ok

end Iroha.Isi.Asset.Maintenance
