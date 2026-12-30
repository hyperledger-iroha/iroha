import Iroha.Core.Catalog

/-! A program outside the registration class leaves the set of accounts alone. -/
namespace Iroha.Isi.Registry.AccountFrame

theorem accounts {σ α} {c : Effects} {p : Prog σ α} (hp : p.Within c) (hc : c.registers = false)
    {w w' : World σ} {a : α} (h : p.run w = .ok (a,w')) : w'.ledger.account = w.ledger.account := by
  induction p generalizing w with
  | ret a' => cases h; rfl
  | fail e => cases h
  | view k ih => exact ih w (hp w) h
  | setFam s k ih => exact ih hp.2 (w := {w with fam := s}) h
  | setAuthz a' k ih => exact ih hp.2 (w := {w with authz := a'}) h
  | ledger e k ih =>
    simp only [Prog.run] at h
    cases he : e.apply w.ledger with
    | error x => rw [he] at h; cases h
    | ok l =>
      rw [he] at h
      refine (ih hp.2 (w := {w with ledger := l}) h).trans ?_
      have ha := hp.1
      cases e with
      | move s t q => exact (Ledger.move_ok he).2.2.2.2.2.2.2.1
      | relocate s t => exact (Ledger.relocate_ok he).2.2.2.2.2.1
      | mint t q => exact (Ledger.mint_ok he).2.2.2.1
      | burn s q => exact (Ledger.burn_ok he).2.2.2.2.2.1
      | account a p => simp [Effects.allows,hc] at ha
      | define d s => simp [Effects.allows,hc] at ha
      | retire d =>
        simp only [LedgerEvent.apply] at he
        split at he <;> cases he
        rfl

end Iroha.Isi.Registry.AccountFrame
