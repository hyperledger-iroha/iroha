import Iroha.Isi.Governance.SccpLight
import Iroha.Isi.Governance.SccpPanel

/-! Reachability of the light-client and pause-panel instructions. -/

namespace Iroha.Isi.Governance.Sccp

namespace Light

inductive Step (v : Verifier) : World State → World State → Prop
  | advance {who n f x} : (Advance.exec v who n f x).run w = .ok ((), w') → Step v w w'
  | report {who n a b} : (ReportEquivocation.exec v who n a b).run w = .ok ((), w') → Step v w w'
  /-- Blocks: time and the transaction's work budget. -/
  | block : w'.fam.clients = w.fam.clients → Step v w w'

/-- A frozen client stays frozen for the same reason at the same head: neither instruction unfreezes
or advances it. Governance re-initialization, through Parliament or the genesis-bound operator,
lies outside these light-client steps. -/
theorem step_frozen {v w w'} (h : Step v w w') (n : Nat) (c : Client) (hc : w.fam.clients n = some c)
    (hf : c.frozen ≠ none) : w'.fam.clients n = some c := by
  cases h with
  | block he => rw [he]; exact hc
  | advance h =>
    rename_i who m f x
    obtain ⟨c', d, hm, hn, _, _, hk⟩ := Advance.sound h
    by_cases e : n = m
    · subst e; rw [hc] at hm; cases hm; exact absurd hn hf
    · rw [hk n e]; exact hc
  | report h =>
    rename_i who m a b
    obtain ⟨c', r, c'', hm, hn, hr, _⟩ := ReportEquivocation.freezes h
    obtain ⟨_, rfl⟩ := (ReportEquivocation.ok_iff ..).1 h
    by_cases e : n = m
    · subst e; rw [hc] at hm; cases hm; exact absurd hn hf
    · simp only [ReportEquivocation.after, hm, hr, put_ne _ _ e]; exact hc

inductive Reachable (v : Verifier) (start : World State) : World State → Prop
  | start : Reachable v start start
  | step : Reachable v start w → Step v w w' → Reachable v start w'

theorem reachable_frozen {v start w} (h : Reachable v start w) (n : Nat) (c : Client)
    (hc : start.fam.clients n = some c) (hf : c.frozen ≠ none) : w.fam.clients n = some c := by
  induction h with
  | start => exact hc
  | step _ hs ih => exact step_frozen hs n c ih hf

end Light

namespace Panel

/-- Every recorded acceptance is a drawn member. -/
def Seated (s : State) : Prop := ∀ p, s.panel = some p → ∀ a ∈ p.accepted, a ∈ p.drawn

/-- Eligible seat holders are drawn members. -/
theorem counts_drawn {w : World State} {p : Standing} {k : Nat} {r : Role} {a : AccountId}
    (h : counts w p k r a = true) : a ∈ p.drawn := by
  unfold counts at h
  simp only [List.any_eq_true, Bool.and_eq_true, beq_iff_eq] at h
  obtain ⟨_, i, _, hi⟩ := h
  exact List.mem_of_getElem? hi

inductive Step : World State → World State → Prop
  | accept {a seq} : (Accept.exec a seq).run w = .ok ((), w') → Step w w'
  | endorse {a i} : (Endorse.exec a i).run w = .ok ((), w') → Step w w'
  /-- Blocks and inputs on the same standing panel. -/
  | other : w'.fam.panel = w.fam.panel → Step w w'

theorem step_seated {w w' : World State} (hs : Seated w.fam) (h : Step w w') : Seated w'.fam := by
  cases h with
  | other he => intro p hp; exact hs p (he ▸ hp)
  | accept h =>
    obtain ⟨_, q, hq, _, hm⟩ := Accept.authority h
    obtain ⟨q', hq', _, hw, _⟩ := Accept.once h
    rw [hq] at hq'; cases hq'
    intro p hp b hb
    rw [hw] at hp; cases hp
    rcases List.mem_cons.1 hb with rfl | hb
    · exact hm
    · exact hs q hq b hb
  | endorse h =>
    rename_i a i
    obtain ⟨p, q, r, hp, hq, hr, hc, hw⟩ := Endorse.context h
    have hd := counts_drawn (hc (counts w q p.seats r a, .unauthorized) (by simp [Endorse.panelChecks]))
    intro x hx b hb
    rw [hw] at hx
    simp only [Endorse.after, hp, hq, hr, Option.bind_some, Option.some.injEq] at hx
    subst hx
    unfold Endorse.joined at hb ⊢
    split at hb
    · rename_i hin; rw [if_pos hin]; exact hs q hq b hb
    · rename_i hin
      rw [if_neg hin]
      rcases List.mem_cons.1 hb with rfl | hb
      · exact hd
      · exact hs q hq b hb

inductive Reachable (start : World State) : World State → Prop
  | start : Reachable start start
  | step : Reachable start w → Step w w' → Reachable start w'

/-- Only drawn members ever hold an accepted seat of the standing panel. -/
theorem reachable_seated {start w : World State} (hs : Seated start.fam) (h : Reachable start w) : Seated w.fam := by
  induction h with
  | start => exact hs
  | step _ hst ih => exact step_seated ih hst

end Panel
end Iroha.Isi.Governance.Sccp
