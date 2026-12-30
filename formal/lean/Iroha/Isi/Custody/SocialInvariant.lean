import Iroha.Isi.Custody.Social

/-! Persistent bonus decisions, and the reserve condition required when the pool and escrow
share a balance. These statements concern the balance projection of the three social handlers. -/

namespace Iroha.Isi.Custody.Social

@[simp] theorem budget_bonus (ctx s q) : (budgetAfter ctx s q).paidBonus = s.paidBonus := by
  unfold budgetAfter; split <;> rfl

theorem bonus_stays {ctx k a w w'} (h : BonusResult ctx k a w w') {id : Nat}
    (hold : w.fam.paidBonus id = some true) : w'.fam.paidBonus id = some true := by
  unfold BonusResult at h
  split at h
  · rw [h]; exact hold
  · obtain ⟨_,_,_,_,_,rfl⟩ := h
    simp [put, hold]

theorem release_stays {ctx k a w w'} (h : Released ctx k a w w') {id : Nat}
    (hold : w.fam.paidBonus id = some true) : w'.fam.paidBonus id = some true := by
  unfold Released at h
  split at h
  · rw [h]; exact hold
  · obtain ⟨_,_,_,hb⟩ := h
    exact bonus_stays hb hold

inductive Step : World State → World State → Prop where
  | sending (h : (send ctx a k q).run w = .ok ((),v)) : Step w v
  | claiming (h : (claim ctx a k).run w = .ok ((),v)) : Step w v
  | cancelling (h : (cancel ctx a k).run w = .ok ((),v)) : Step w v

theorem bonus_persistent {w v} (h : Step w v) {id : Nat} (hb : w.fam.paidBonus id = some true) :
    v.fam.paidBonus id = some true := by
  cases h with
  | sending hs =>
    obtain ⟨_,_,_,h⟩ := (send_ok ..).1 hs
    unfold Sent at h; split at h
    · obtain ⟨_,_,_,_,_,hr⟩ := h; exact bonus_stays hr hb
    · obtain ⟨_,_,_,_,rfl⟩ := h; exact hb
  | claiming hc =>
    obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,h⟩ := (claim_ok ..).1 hc
    apply release_stays h
    simpa [updatedCounters] using hb
  | cancelling hc =>
    obtain ⟨_,_,_,_,_,_,_,rfl⟩ := (cancel_ok ..).1 hc; exact hb

inductive Reach (w : World State) : World State → Prop where
  | refl : Reach w w
  | next : Reach w v → Step v t → Reach w t

theorem bonus_reachable {w v} (h : Reach w v) {id : Nat} (hb : w.fam.paidBonus id = some true) :
    v.fam.paidBonus id = some true := by
  induction h with
  | refl => exact hb
  | next _ hs ih => exact bonus_persistent hs ih

def obligations (s : State) (digests : List Nat) : Nat :=
  (digests.map fun d => ((s.escrows d).map (·.amount)).getD 0).sum

/-- At the face-value movement boundary any successful reward debit from an exactly backed
shared bucket leaves it below its pending obligations. The caller's outstanding escrow rows
are unchanged. This is a conditional local obstruction to a general solvency proof. -/
theorem shared_pool_reserve_counterexample {ctx k dst q w w' digests}
    (h : (rewardMove ctx k dst q).run w = .ok ((),w'))
    (shared : ctx.cfg.pool = ctx.cfg.escrow) (distinct : ctx.cfg.pool ≠ dst)
    (backed : ∀ i j, ctx.kernel.route ctx.cfg.asset ctx.cfg.pool dst = some (i,j) →
      w.ledger.amount ⟨ctx.cfg.escrow,ctx.cfg.asset,i⟩ = obligations w.fam digests) :
    ∃ i, w'.ledger.amount ⟨ctx.cfg.escrow,ctx.cfg.asset,i⟩ < obligations w'.fam digests := by
  obtain ⟨_,l,⟨hq,i,j,hr,_,hm⟩,rfl⟩ := rewardMove_ok.1 h
  obtain ⟨_,hle,_,_,_,_,_,_,ha⟩ := Ledger.move_ok hm
  have eq := backed i j hr
  rw [← shared] at eq ⊢
  refine ⟨i,?_⟩
  change l.amount _ < obligations w.fam digests
  simp only [ha, AssetKey.mk.injEq, distinct, false_and, ↓reduceIte]
  omega

end Iroha.Isi.Custody.Social
