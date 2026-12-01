import Iroha.Isi.Governance.ParliamentCreate

/-! The attempt register over every plain Parliament instruction and the due-certificate pass. -/

namespace Iroha.Isi.Governance.Parliament

/-- Executing the due certificate (`mark_enacted`, `mark_superseded`, `mark_execution_failed`):
certified, at the exact height, once. -/
inductive Due : State → State → Prop
  | mark {s : State} {i : Nat} {a : Attempt} {c : Certificate} {t : Status} (ha : s.attempts i = some a) (hs : a.status = .certified) (hc : a.certificate = some c)
      (hh : c.enactAt = s.venv.env.height) (ht : t = .enacted ∨ t = .superseded ∨ t = .failed) :
      Due s { s with attempts := put s.attempts i (some { a with status := t }) }

inductive Step' (ch : Chain) : World State → World State → Prop
  | create {who p n} : (CreateParliamentGovernanceAttempt.exec ch who p n).run w = .ok ((), w') → Step' ch w w'
  | submit {who i t valid} : (SubmitParliamentLifecycleTransition.exec who i t valid).run w = .ok ((), w') → Step' ch w w'
  | due : Due w.fam s' → Step' ch w { w with fam := s' }
  /-- Anything that leaves the attempts alone. -/
  | other : w'.fam.attempts = w.fam.attempts → Step' ch w w'

/-- Progress of a status: active, certified, terminal. -/
def rank : Status → Nat
  | .active => 0 | .certified => 1 | _ => 2

/-- What every later state keeps of an attempt. -/
structure Later (a b : Attempt) : Prop where
  id : b.id = a.id
  content : b.content = a.content
  sequence : b.sequence = a.sequence
  risk : a.risk ≤ b.risk
  cert : a.certificate.isSome = true → b.certificate = a.certificate
  progress : rank a.status ≤ rank b.status
  terminal : rank a.status = 2 → b = a

theorem Later.refl (a : Attempt) : Later a a :=
  ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, Nat.le_refl _, fun _ => rfl⟩

theorem Later.trans {a b c : Attempt} (h : Later a b) (k : Later b c) : Later a c where
  id := k.id.trans h.id
  content := k.content.trans h.content
  sequence := k.sequence.trans h.sequence
  risk := Nat.le_trans h.risk k.risk
  cert hs := (k.cert (by rw [h.cert hs]; exact hs)).trans (h.cert hs)
  progress := Nat.le_trans h.progress k.progress
  terminal ht := by
    have := h.terminal ht
    subst this
    exact k.terminal ht

/-- Reachable attempts only move forward: stored once, identity and certificate fixed, status never
back, and a terminal attempt never changes again. -/
theorem step_later {ch w w'} (h : Step' ch w w') (id : Nat) {a : Attempt}
    (ha : w.fam.attempts id = some a) : ∃ b, w'.fam.attempts id = some b ∧ Later a b := by
  cases h with
  | other he => exact ⟨a, by rw [he]; exact ha, Later.refl a⟩
  | create h =>
    rename_i who p n
    obtain ⟨hn, _, _⟩ := CreateParliamentGovernanceAttempt.fresh h
    obtain ⟨_, rfl⟩ := (CreateParliamentGovernanceAttempt.ok_iff ..).1 h
    refine ⟨a, ?_, Later.refl a⟩
    have hne : id ≠ ch.attemptId p.content n := fun e => by rw [e, hn] at ha; cases ha
    simp only [created, newAttempt, put_ne _ _ hne, ha]
  | submit h =>
    rename_i who id' t valid
    obtain ⟨x, hst, hx, _, hc, rfl⟩ := (SubmitParliamentLifecycleTransition.ok_iff ..).1 h
    by_cases e : id = id'
    · subst e
      rw [ha] at hx; cases hx
      have hd := dispatch_life (s := w.fam) (who := who) (id := id) (a := a) (t := t) (fun g hg => hc g
        (by simp only [submitChecks, List.mem_append]; exact .inl (.inr hg)))
      refine ⟨(dispatch w.fam who id a t).2.1, by simp [submitted], ?_⟩
      have hact : a.status = .active := by
        have := hd.1
        simp only [Attempt.isActive, Bool.and_eq_true, beq_iff_eq] at this
        exact this.2
      exact ⟨hd.2.id, hd.2.content, hd.2.sequence, hd.2.risk, hd.2.cert, by rw [hact]; exact Nat.zero_le _,
        fun hr => by rw [hact] at hr; cases hr⟩
    · exact ⟨a, by simp only [submitted, put_ne _ _ e, ha], Later.refl a⟩
  | due h =>
    cases h with
    | mark hx hs hc hh ht =>
      rename_i id' x c t
      by_cases e : id = id'
      · subst e
        rw [ha] at hx; cases hx
        refine ⟨{ a with status := t }, by simp only [put_same], rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, ?_, ?_⟩
        · show rank a.status ≤ rank t
          rw [hs]; rcases ht with rfl | rfl | rfl <;> decide
        · intro hr; rw [hs] at hr; cases hr
      · exact ⟨a, by simp only [put_ne _ _ e, ha], Later.refl a⟩

inductive Reachable (ch : Chain) (start : World State) : World State → Prop
  | start : Reachable ch start start
  | step : Reachable ch start w → Step' ch w w' → Reachable ch start w'

theorem reachable_later {ch start w} (h : Reachable ch start w) (id : Nat) {a : Attempt}
    (ha : start.fam.attempts id = some a) : ∃ b, w.fam.attempts id = some b ∧ Later a b := by
  induction h with
  | start => exact ⟨a, ha, Later.refl a⟩
  | step _ hs ih =>
    obtain ⟨b, hb, hl⟩ := ih
    obtain ⟨c, hc, hk⟩ := step_later hs id hb
    exact ⟨c, hc, hl.trans hk⟩

end Iroha.Isi.Governance.Parliament
