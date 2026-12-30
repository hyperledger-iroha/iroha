import Iroha.Isi.Asset.BatchCommon

/-! Source authorization for both batch modes is checked using the physical scope of the
source at the start of each leg. The observed overlay agrees with a successful Core run. -/
namespace Iroha.Isi.Asset.Batch

theorem preAdmission_owner {a : AccountId} {e : Entry} {w : Numeric.W} {cs}
    (hm : Numeric.preAdmission w a e.source e.amount true = .ok cs) :
    ∃ k, Routing.resolve w.fam.routing w.ledger e.source = .ok k ∧ Numeric.sourceAuthority w a k := by
  unfold Numeric.preAdmission at hm
  cases hk : Routing.resolve w.fam.routing w.ledger e.source with
  | error err =>
    simp only [hk,Bind.bind,Except.bind,if_true] at hm
    repeat first | contradiction | split at hm
  | ok k =>
    refine ⟨k,rfl,?_⟩
    cases ha : Numeric.sourceAuthority w a k with
    | true => rfl
    | false =>
      simp only [hk,ha,check,Bool.false_eq_true,if_false,if_true,Bind.bind,Except.bind] at hm
      repeat first | contradiction | split at hm


theorem observed_success (p : Prog σ α) (w v : World σ) (x : α) :
    observed p w = (.ok x,v) ↔ p.run w = .ok (x,v) := by
  induction p generalizing w with
  | ret a => simp [observed,Prog.run]
  | fail e => simp [observed,Prog.run]
  | view k ih => exact ih _ _
  | setFam s k ih => exact ih _
  | setAuthz a k ih => exact ih _
  | ledger e k ih =>
    cases h : e.apply w.ledger <;> simp [observed,Prog.run,h,ih]

end Iroha.Isi.Asset.Batch
