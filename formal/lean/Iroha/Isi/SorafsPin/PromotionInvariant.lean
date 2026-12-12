import Iroha.Isi.SorafsPin.Promotion

/-!
# Final-promotion operation journal invariant
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

def live (h : OpHead) : Nat := if h.active.isSome then 1 else 0

/-- One deployment's operation journal. -/
structure OpsOk (s : State) (d : Nat) : Prop where
  fence : (s.heads d).fence = (s.heads d).admissions
  bound : (s.heads d).admissions ≤ maxOperations
  rows : (s.heads d).rev + live (s.heads d) = 2 * (s.heads d).admissions
  audit : (s.heads d).audit.seq + live (s.heads d) ≤ (s.heads d).admissions
  digest : (s.heads d).audit.seq = 0 ↔ (s.heads d).audit.digest = 0
  active : ∀ id, (s.heads d).active = some id →
    ∃ o, s.slots d id = some (s.heads d, o) ∧ o.outcome = .reserved
  slot : ∀ id h o, s.slots d id = some (h, o) → o.intent.id = id ∧
    (o.outcome = .reserved → (s.heads d).active = some id)
  room : ∀ n, (s.heads d).rev < n → s.ops d n = none

/-- What a staged row is. -/
inductive Planned (s : State) (d : Nat) (o : Op) : Prop
  | fresh (h1 : o.outcome = .reserved) (h2 : s.slots d o.intent.id = none)
      (h3 : (s.heads d).active = none) (h4 : o.rev = (s.heads d).rev + 1)
      (h5 : o.reservation.fence = (s.heads d).fence + 1)
      (h6 : (s.heads d).admissions < maxOperations)
  | close (old : Op) (h1 : s.slots d o.intent.id = some (s.heads d, old))
      (h2 : old.outcome = .reserved) (h3 : (s.heads d).active = some o.intent.id)
      (h4 : o.rev = (s.heads d).rev + 1) (h5 : o.outcome ≠ .reserved)
      (h6 : ∀ c, o.outcome = .completed c →
        c.audit.seq = (s.heads d).audit.seq + 1 ∧ c.audit.digest ≠ 0)

theorem staged_other (env : OpEnv) (s : State) (d d' : Nat) (o : Option Op) (h : d' ≠ d)
    (ok : OpsOk s d') : OpsOk (staged env s d o) d' := by
  cases o with
  | none => exact ok
  | some o =>
    have h1 : (staged env s d (some o)).heads d' = s.heads d' := by simp [staged, h]
    have h2 : ∀ n, (staged env s d (some o)).ops d' n = s.ops d' n := by intro n; simp [staged, upd2, h]
    have h3 : ∀ n, (staged env s d (some o)).slots d' n = s.slots d' n := by intro n; simp [staged, upd2, h]
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · rw [h1]; exact ok.fence
    · rw [h1]; exact ok.bound
    · rw [h1]; exact ok.rows
    · rw [h1]; exact ok.audit
    · rw [h1]; exact ok.digest
    · rw [h1]; intro id hid; rw [h3]; exact ok.active id hid
    · intro id x y hx; rw [h3] at hx; rw [h1]; exact ok.slot id x y hx
    · intro n hn; rw [h1] at hn; rw [h2]; exact ok.room n hn

theorem staged_fresh (env : OpEnv) {s : State} {d : Nat} {o : Op} (ok : OpsOk s d)
    (h1 : o.outcome = .reserved)
    (h3 : (s.heads d).active = none) (h4 : o.rev = (s.heads d).rev + 1)
    (h5 : o.reservation.fence = (s.heads d).fence + 1)
    (h6 : (s.heads d).admissions < maxOperations) : OpsOk (staged env s d (some o)) d := by
  have hh : (staged env s d (some o)).heads d = reservedHead env (s.heads d) o := by simp [staged, h1]
  have hl : live (s.heads d) = 0 := by simp [live, h3]
  have hl' : live (reservedHead env (s.heads d) o) = 1 := by simp [live, reservedHead]
  have hr := ok.rows
  have ha := ok.audit
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · rw [hh]; simp only [reservedHead, h5, ok.fence]
  · rw [hh]; simp only [reservedHead]; omega
  · rw [hh, hl']; simp only [reservedHead, h4]; omega
  · rw [hh, hl']; simp only [reservedHead]; omega
  · rw [hh]; exact ok.digest
  · rw [hh]
    intro id hid
    simp only [reservedHead, Option.some.injEq] at hid
    subst hid
    exact ⟨o, by simp [staged, upd2, h1, reservedHead], h1⟩
  · intro id h x hx
    rw [hh]
    simp only [staged, upd2] at hx
    split at hx
    · rename_i hc
      simp only [Option.some.injEq, Prod.mk.injEq] at hx
      obtain ⟨_, rfl⟩ := hx
      exact ⟨hc.2.symm, fun _ => by simp [reservedHead, hc.2]⟩
    · obtain ⟨g1, g2⟩ := ok.slot id h x hx
      exact ⟨g1, fun hres => by have := g2 hres; rw [h3] at this; cases this⟩
  · rw [hh]
    intro n hn
    simp only [reservedHead, h4] at hn
    have hne : n ≠ o.rev := by omega
    simp only [staged, upd2, hne, and_false, if_false]
    exact ok.room n (by omega)

theorem staged_close (env : OpEnv) {s : State} {d : Nat} {o : Op} (ok : OpsOk s d)
    (h3 : (s.heads d).active = some o.intent.id) (h4 : o.rev = (s.heads d).rev + 1)
    (h5 : o.outcome ≠ .reserved)
    (h6 : ∀ c, o.outcome = .completed c → c.audit.seq = (s.heads d).audit.seq + 1 ∧ c.audit.digest ≠ 0) :
    OpsOk (staged env s d (some o)) d := by
  have hh : (staged env s d (some o)).heads d = closedHead env (s.heads d) o := by simp [staged, h5]
  have hl : live (s.heads d) = 1 := by simp [live, h3]
  have hl' : live (closedHead env (s.heads d) o) = 0 := by simp [live, closedHead]
  have hr := ok.rows
  have ha := ok.audit
  have hdg := ok.digest
  have haud : (closedHead env (s.heads d) o).audit.seq ≤ (s.heads d).audit.seq + 1 ∧
      ((closedHead env (s.heads d) o).audit.seq = 0 ↔ (closedHead env (s.heads d) o).audit.digest = 0) := by
    simp only [closedHead]
    cases ho : o.outcome with
    | completed c =>
      obtain ⟨g1, g2⟩ := h6 c ho
      simp only
      exact ⟨by omega, ⟨fun h => by omega, fun h => absurd h g2⟩⟩
    | reserved => exact absurd ho h5
    | expired => exact ⟨Nat.le_succ _, hdg⟩
    | invalidated => exact ⟨Nat.le_succ _, hdg⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · rw [hh]; exact ok.fence
  · rw [hh]; exact ok.bound
  · rw [hh, hl']; simp only [closedHead, h4]; omega
  · rw [hh, hl']
    have : (closedHead env (s.heads d) o).admissions = (s.heads d).admissions := rfl
    omega
  · rw [hh]; exact haud.2
  · rw [hh]; intro id hid; simp [closedHead] at hid
  · intro id h x hx
    rw [hh]
    simp only [staged, upd2] at hx
    split at hx
    · rename_i hc
      simp only [Option.some.injEq, Prod.mk.injEq] at hx
      obtain ⟨_, rfl⟩ := hx
      exact ⟨hc.2.symm, fun hres => absurd hres h5⟩
    · rename_i hc
      obtain ⟨g1, g2⟩ := ok.slot id h x hx
      refine ⟨g1, fun hres => ?_⟩
      have := g2 hres
      rw [h3] at this
      exact (hc ⟨trivial, (Option.some.inj this).symm⟩).elim
  · rw [hh]
    intro n hn
    simp only [closedHead, h4] at hn
    have hne : n ≠ o.rev := by omega
    simp only [staged, upd2, hne, and_false, if_false]
    exact ok.room n (by omega)

theorem staged_ok (env : OpEnv) {s : State} {d : Nat} {o : Option Op} (ok : ∀ d, OpsOk s d)
    (hp : ∀ x, o = some x → Planned s d x) : ∀ d', OpsOk (staged env s d o) d' := by
  intro d'
  by_cases hd : d' = d
  · subst hd
    cases o with
    | none => exact ok d'
    | some x =>
      cases hp x rfl with
      | fresh h1 h2 h3 h4 h5 h6 => exact staged_fresh env (ok d') h1 h3 h4 h5 h6
      | close old h1 h2 h3 h4 h5 h6 => exact staged_close env (ok d') h3 h4 h5 h6
  · exact staged_other env s d d' o hd (ok d')

/-- The operation journal does not read block context, origins, custody or the control journals. -/
theorem OpsOk.congr {s t : State} (h1 : t.heads = s.heads) (h2 : t.ops = s.ops)
    (h3 : t.slots = s.slots) {d : Nat} (ok : OpsOk s d) : OpsOk t d := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · rw [h1]; exact ok.fence
  · rw [h1]; exact ok.bound
  · rw [h1]; exact ok.rows
  · rw [h1]; exact ok.audit
  · rw [h1]; exact ok.digest
  · rw [h1, h3]; exact ok.active
  · rw [h1, h3]; exact ok.slot
  · rw [h1, h2]; exact ok.room

theorem Planned.congr {s t : State} (h1 : t.heads = s.heads) (h3 : t.slots = s.slots) {d : Nat}
    {o : Op} (h : Planned s d o) : Planned t d o := by
  cases h with
  | fresh a b c e f g => exact .fresh a (h3 ▸ b) (h1 ▸ c) (h1 ▸ e) (h1 ▸ f) (h1 ▸ g)
  | close old a b c e f g => exact .close old (by rw [h1, h3]; exact a) b (h1 ▸ c) (h1 ▸ e) f (h1 ▸ g)

end Iroha.Isi.SorafsPin.Promotion
