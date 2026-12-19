import Iroha.Isi.Privacy.SpartanUnload

/-! Family induction for arbitrary interleavings of the three Spartan wire instructions. -/
namespace Iroha.Isi.Privacy.Spartan

inductive Reachable (c : Crypto) (start : World State) : World State → Prop
  | initial : Reachable c start start
  | installation : Reachable c start w → (install c a i).run w = .ok ((),v) → Reachable c start v
  | activation : Reachable c start w → (activate c a q k).run w = .ok ((),v) → Reachable c start v
  | payout : Reachable c start w → (unload c a q).run w = .ok ((),v) → Reachable c start v

theorem reachable_supply (h : Reachable c start w) : w.ledger.supply = start.ledger.supply := by
  induction h with
  | initial => rfl
  | installation _ hs ih => exact ((install_within _ _ _).supply_eq rfl rfl rfl hs).trans ih
  | activation _ hs ih => exact ((activate_within _ _ _ _).supply_eq rfl rfl rfl hs).trans ih
  | payout _ hs ih => exact (conservation hs).trans ih

theorem paid_programs (h : Paid c a w v p) : v.fam.programs = w.fam.programs := by
  cases p with
  | none => obtain rfl := h; rfl
  | some k => obtain ⟨_,_,rfl⟩ := h; rfl

theorem activation_programs (h : (activate c a q k).run w = .ok ((),v)) :
    v.fam.programs = w.fam.programs := by
  obtain ⟨_,rfl⟩ := activate_ok.mp h
  change (activationAfter c q k w).programs = w.fam.programs
  simp only [activationAfter]
  split <;> rfl

theorem reachable_programs (h : Reachable c start w) (old : start.fam.programs k = some i) :
    w.fam.programs k = some i := by
  induction h with
  | initial => exact old
  | installation _ hs ih => exact install_immutable hs ih
  | activation _ hs ih => rw [activation_programs hs]; exact ih
  | payout _ hs ih =>
    obtain ⟨_,_,_,_,_,_,_,hp⟩ := unload_ok.mp hs
    rw [paid_programs hp]
    exact ih

theorem reachable_payouts (h : Reachable c start w) (old : start.fam.payouts k = some cell) :
    w.fam.payouts k = some cell := by
  induction h with
  | initial => exact old
  | installation _ hs ih =>
    obtain ⟨_,rfl⟩ := install_ok.mp hs
    simp only [installAfter]
    split <;> exact ih
  | activation _ hs ih =>
    obtain ⟨_,rfl⟩ := activate_ok.mp hs
    simp only [activationAfter]
    split <;> exact ih
  | payout _ hs ih => exact unload_payout_retained hs ih

end Iroha.Isi.Privacy.Spartan
