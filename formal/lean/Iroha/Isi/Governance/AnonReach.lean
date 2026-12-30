import Iroha.Isi.Governance.AnonSubmit

/-! The anonymous attempt register over every instruction of the family. -/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Status)

/-- The due index lists exactly the stored nonterminal attempts, each once. -/
structure Inv (s : State) : Prop where
  due : ∀ id, id ∈ s.due ↔ ∃ a, s.attempts id = some a ∧ terminal a.status = false
  once : s.due.Nodup

theorem inv_store {s : State} (hi : Inv s) (id : Nat) (a : Attempt) : Inv (store s id a) := by
  refine ⟨fun x => ?_, ?_⟩
  · simp only [store]
    by_cases e : x = id
    · subst e
      simp only [put_same, Option.some.injEq, exists_eq_left']
      cases ht : terminal a.status with
      | true => simp
      | false =>
        simp only [Bool.false_eq_true, if_false, iff_true]
        split
        · rename_i hc; simpa using hc
        · simp
    · simp only [put_ne _ _ e, ← hi.due x]
      cases terminal a.status with
      | true => simp [e]
      | false =>
        simp only [Bool.false_eq_true, if_false]
        split
        · rfl
        · simp [e]
  · simp only [store]
    split
    · exact hi.once.filter _
    · split
      · exact hi.once
      · rename_i hc
        exact List.nodup_cons.2 ⟨by simpa using hc, hi.once⟩

/-- What every later state keeps of an attempt. -/
structure Kept (a b : Attempt) : Prop where
  id : b.id = a.id
  content : b.content = a.content
  sequence : b.sequence = a.sequence
  operator : b.operator = a.operator
  risk : a.risk ≤ b.risk

theorem Kept.refl (a : Attempt) : Kept a a := ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩

theorem Kept.trans {a b c : Attempt} (h : Kept a b) (k : Kept b c) : Kept a c :=
  ⟨k.id.trans h.id, k.content.trans h.content, k.sequence.trans h.sequence, k.operator.trans h.operator,
    Nat.le_trans h.risk k.risk⟩

inductive Reg (env : Env) : World State → World State → Prop
  | create {who r n} : (CreateAttempt.exec env who r n).run w = .ok ((), w') → Reg env w w'
  | runtime {who tag small i} : (CreateRuntimeUpgradeAttempt.exec env who tag small i).run w = .ok ((), w') →
      Reg env w w'
  | submit {who i t valid} : (Submit.exec env who i t valid).run w = .ok ((), w') → Reg env w w'
  | credential {who i e k} : (RegisterCredential.exec env who i e k).run w = .ok ((), w') → Reg env w w'
  /-- New block facts and new one-use originals; the register is untouched. -/
  | other : w'.fam.attempts = w.fam.attempts → w'.fam.due = w.fam.due → Reg env w w'

theorem inv_congr {s s' : State} (hi : Inv s) (ha : s'.attempts = s.attempts) (hd : s'.due = s.due) :
    Inv s' := ⟨fun id => by rw [hd, ha]; exact hi.due id, by rw [hd]; exact hi.once⟩

theorem answered_kept (a b i y) : Kept a (answered a b i y) := ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩

/-- One instruction keeps the index exact and every attempt's identity. -/
theorem reg_step {env w w'} (hi : Inv w.fam) (h : Reg env w w') : Inv w'.fam ∧
    ∀ id a, w.fam.attempts id = some a → ∃ b, w'.fam.attempts id = some b ∧ Kept a b := by
  have keep : ∀ {s : State} {i : Nat} {x : Attempt}, (∀ a, s.attempts i = some a → Kept a x) →
      ∀ id a, s.attempts id = some a → ∃ b, (store s i x).attempts id = some b ∧ Kept a b := by
    intro s i x hk id a ha
    by_cases e : id = i
    · subst e; exact ⟨x, by simp [store], hk a ha⟩
    · exact ⟨a, by simp only [store, put_ne _ _ e, ha], Kept.refl a⟩
  cases h with
  | other ha hd => exact ⟨inv_congr hi ha hd, fun id a h => ⟨a, by rw [ha]; exact h, Kept.refl a⟩⟩
  | create h =>
    have hn := (CreateAttempt.fresh h).1
    obtain ⟨_, rfl⟩ := (CreateAttempt.ok_iff ..).1 h
    exact ⟨inv_store hi _ _, keep fun a ha => by rw [hn] at ha; cases ha⟩
  | runtime h =>
    have hn := (CreateRuntimeUpgradeAttempt.one_shot h).2.2
    obtain ⟨_, rfl⟩ := (CreateRuntimeUpgradeAttempt.ok_iff ..).1 h
    refine ⟨inv_congr (inv_store hi _ _) rfl rfl, fun id a ha => ?_⟩
    exact keep (fun a ha => by rw [hn] at ha; cases ha) id a ha
  | submit h =>
    obtain ⟨a, ha, hc, rfl⟩ := (Submit.ok_iff ..).1 h
    have hd := (dispatch_core (fun g hg => hc g (List.mem_append_right _ hg))).2
    refine ⟨inv_store hi _ _, keep fun x hx => ?_⟩
    rw [ha] at hx; cases hx
    exact ⟨hd.id, hd.content, hd.sequence, hd.operator, hd.risk⟩
  | credential h =>
    obtain ⟨a, b, ha, _, _, rfl⟩ := (RegisterCredential.ok_iff ..).1 h
    refine ⟨inv_congr (inv_store hi _ _) rfl rfl, fun id x hx => ?_⟩
    exact keep (fun x hx => by rw [ha] at hx; cases hx; exact answered_kept ..) id x hx

inductive Reachable (env : Env) (start : World State) : World State → Prop
  | start : Reachable env start start
  | step : Reachable env start w → Reg env w w' → Reachable env start w'

/-- Empty registers and cuts accepted by `validate_cut` satisfy this hypothesis.
For each economic row, `validate_retained` would require a qualified release. -/
def NoEconomic (env : Env) (rows : Nat → Option Attempt) : Prop :=
  ∀ id a, rows id = some a → env.isEconomic a.content = false

private theorem no_economic_store {env rows id} {a : Attempt} (hi : NoEconomic env rows)
    (excluded : env.isEconomic a.content = false) :
    NoEconomic env (put rows id (some a)) := by
  intro x b hb
  by_cases e : x = id
  · subst e
    simp only [put_same, Option.some.injEq] at hb
    cases hb
    exact excluded
  · rw [put_ne _ _ e] at hb
    exact hi x b hb

private theorem runtime_no_economic {env who tag small i w w'}
    (h : (CreateRuntimeUpgradeAttempt.exec env who tag small i).run w = .ok ((), w')) :
    env.isEconomic (CreateRuntimeUpgradeAttempt.target w.fam i).1.content = false := by
  have hc := ((CreateRuntimeUpgradeAttempt.ok_iff ..).1 h).1
  have guard := hc (!env.isEconomic (CreateRuntimeUpgradeAttempt.target w.fam i).1.content, .policy)
    (by simp [CreateRuntimeUpgradeAttempt.checks, createChecks])
  simpa using guard

/-- Every modeled instruction preserves the release restriction. Both creators go
through the qualified-ballot check, including when retrying an older proposal. -/
theorem reachable_no_economic {env} {start w : World State} (init : NoEconomic env start.fam.attempts)
    (h : Reachable env start w) : NoEconomic env w.fam.attempts := by
  induction h with
  | start => exact init
  | step _ hs ih =>
    cases hs with
    | other ha _ => rw [ha]; exact ih
    | create h =>
      have excluded := CreateAttempt.no_economic_attempt h
      obtain ⟨_, rfl⟩ := (CreateAttempt.ok_iff ..).1 h
      apply no_economic_store ih
      exact excluded
    | runtime h =>
      have excluded := runtime_no_economic h
      obtain ⟨_, rfl⟩ := (CreateRuntimeUpgradeAttempt.ok_iff ..).1 h
      apply no_economic_store ih
      exact excluded
    | submit h =>
      obtain ⟨a, ha, hc, rfl⟩ := (Submit.ok_iff ..).1 h
      have hd := (dispatch_core (fun g hg => hc g (List.mem_append_right _ hg))).2
      apply no_economic_store ih
      rw [hd.content]
      exact ih _ _ ha
    | credential h =>
      obtain ⟨a, b, ha, _, _, rfl⟩ := (RegisterCredential.ok_iff ..).1 h
      apply no_economic_store ih
      exact ih _ _ ha

/-- Reachable registers list exactly their nonterminal attempts, and an attempt keeps its
identifier, proposal, sequence and operator; its risk tier never drops. -/
theorem reachable_register {env start w} (hi : Inv start.fam) (h : Reachable env start w) :
    Inv w.fam ∧ ∀ id a, start.fam.attempts id = some a → ∃ b, w.fam.attempts id = some b ∧ Kept a b := by
  induction h with
  | start => exact ⟨hi, fun id a ha => ⟨a, ha, Kept.refl a⟩⟩
  | step _ hs ih =>
    obtain ⟨h₁, h₂⟩ := reg_step ih.1 hs
    refine ⟨h₁, fun id a ha => ?_⟩
    obtain ⟨b, hb, hk⟩ := ih.2 id a ha
    obtain ⟨c, hc, hl⟩ := h₂ id b hb
    exact ⟨c, hc, hk.trans hl⟩

end Iroha.Isi.Governance.Anonymous
