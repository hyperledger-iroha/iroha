import Iroha.Isi.SorafsMarket.Moderation.Reachable

/-! # SoraFS moderation: counterexamples about appeal intake

The intake names a deposit lock and a proof token by digest. The handler only records that the
digests are now consumed: it never looks for the lock, its owner or its amount. -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- **Finding.** Whether an intake is accepted does not depend on any balance: the same intake is
accepted in every ledger in which the appellant account merely exists, so no deposit backs it. -/
theorem Submit.unbacked_counterexample {b a i w w'} (h : (Submit.exec b a i).run w = .ok ((), w'))
    (l : Ledger) (hl : l.account a = true) :
    (Submit.exec b a i).run { w with ledger := l } = .ok ((), { w' with ledger := l }) := by
  obtain ⟨h1, h2, _, h4, h5, p, h6, h7, n, h8, q, h9, s, hs, rfl⟩ := (Submit.ok_iff ..).1 h
  exact (Submit.ok_iff ..).2 ⟨h1, h2, hl, h4, h5, p, h6, h7, n, h8, q, h9, s, hs, rfl⟩

/-- **Finding.** Once any account has submitted an intake that names a deposit lock, every other
intake naming the same lock is refused forever, whoever owns the lock. -/
theorem Submit.deposit_captured_counterexample {b a i w w'}
    (h : (Submit.exec b a i).run w = .ok ((), w')) (b' : Block) (a' : AccountId) (i' : Intake)
    (hd : i'.deposit = i.deposit) (w'' : World State) :
    (Submit.exec b' a' i').run w' ≠ .ok ((), w'') := by
  intro h'
  have h1 := (Submit.once h).2.2.2.2.1
  have h2 := (Submit.once h').2.1
  rw [hd] at h2
  rw [h2] at h1
  cases h1

/-- The same holds for proof tokens. -/
theorem Submit.token_captured_counterexample {b a i w w'}
    (h : (Submit.exec b a i).run w = .ok ((), w')) (b' : Block) (a' : AccountId) (i' : Intake)
    (hd : i'.token = i.token) (w'' : World State) :
    (Submit.exec b' a' i').run w' ≠ .ok ((), w'') := by
  intro h'
  have h1 := (Submit.once h).2.2.2.2.2
  have h2 := (Submit.once h').2.2.1
  rw [hd] at h2
  rw [h2] at h1
  cases h1

/-- **Finding.** A full anchor schedule refuses every further intake. Intakes are permissionless and
unbacked, and an entry leaves the schedule only when its registration deadline passes. -/
theorem Submit.schedule_full_counterexample {w : World State} (hf : 1024 ≤ w.fam.anchors.length)
    (b : Block) (a : AccountId) (i : Intake) (w' : World State) :
    (Submit.exec b a i).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, _, _, p, _, _, n, _, q, hq, _⟩ := (Submit.ok_iff ..).1 h
  simp only [State.schedule, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    decide_eq_true_eq] at hq
  obtain ⟨_, _, _, hlt, _⟩ := hq
  omega

/-- No moderation instruction that requires the registration phase or the acceptance phase succeeds
on an appeal whose window has passed; `Register`, `Accept`, `Sortition` and `Activate` are the only
handlers that read those phases, so the appeal keeps its status forever. -/
theorem late_appeal_stuck {w : World State} {key p} (hp : w.fam.appeal key = some p) :
    (p.status = .registering → p.intake.acceptBy < p.intake.commitBy →
      (∀ x a c, c.key = key → p.intake.acceptBy < x.nowMs → ∀ w',
        (Sortition.exec x a c).run w ≠ .ok ((), w')) ∧
      (∀ b a c, c.key = key → ∀ w', (Accept.exec b a c).run w ≠ .ok ((), w')) ∧
      (∀ b a c, c.key = key → ∀ w', (Activate.exec b a c).run w ≠ .ok ((), w'))) ∧
    (p.status = .awaiting →
      (∀ b a c, c.key = key → p.intake.commitBy ≤ b.nowMs → ∀ w',
        (Activate.exec b a c).run w ≠ .ok ((), w')) ∧
      (∀ x a c, c.key = key → ∀ w', (Sortition.exec x a c).run w ≠ .ok ((), w'))) := by
  refine ⟨fun hs _ => ⟨fun x a c hk hl w' => ?_, fun b a c hk w' h => ?_, fun b a c hk w' h => ?_⟩,
    fun hs => ⟨fun b a c hk hl w' => ?_, fun x a c hk w' h => ?_⟩⟩
  · subst hk; exact Sortition.late_counterexample hp hl w'
  · subst hk
    obtain ⟨_, _, _, q, hq, _, ho, _⟩ := (Accept.ok_iff ..).1 h
    rw [hp] at hq; cases hq
    simp [Accept.open_, hs] at ho
  · subst hk
    obtain ⟨q, hq, hst, _⟩ := Activate.window h
    rw [hp] at hq; cases hq
    rw [hs] at hst; cases hst
  · subst hk; exact Activate.late_counterexample hp hl w'
  · subst hk
    obtain ⟨_, _, _, _, _, _, _, _, q, hq, hr, _⟩ := (Sortition.ok_iff ..).1 h
    rw [hp] at hq; cases hq
    simp [Sortition.ready, hs] at hr

end Iroha.Isi.SorafsMarket.Moderation
