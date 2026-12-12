import Iroha.Isi.Finance.StakingCustodyInvariant

/-! A successful claim installs an immutable receipt. Every later staking command keeps it,
including subsequent reward claims at new sequences. -/
namespace Iroha.Isi.Finance.Staking

theorem transfer_keeps_rewards (leg a k src dst q ds g) {w v : World State}
    (h : (transfer leg a k src dst q ds g).run w = .ok ((),v)) : v.fam.rewards = w.fam.rewards := by
  by_cases hd : leg = .deposit
  · subst leg
    obtain ⟨_,b,p,m,held,r,n,_,hp,_,_,ht,rfl⟩ := (deposit_ok ..).mp h
    have eq := (take_keeps_frame _ _ _ _ ht).trans (prepare_keeps_frame _ _ _ _ _ _ hp)
    exact congrArg StakingFrame.rewards eq
  · obtain ⟨_,_,held,r,p,m,_,_,hp,ht⟩ := (debit_ok leg a k src dst q ds g hd ..).mp h
    have eq := (take_keeps_frame _ _ _ _ ht).trans (prepare_keeps_frame _ _ _ _ _ _ hp)
    exact congrArg StakingFrame.rewards eq

theorem registration_keeps_rewards (a x ca) {w v : World State} (h : RegistrationGuards a x ca w v) :
    v.fam.rewards = w.fam.rewards := by
  obtain ⟨_,_,_,_,_,s,r,m,hs,_,ht,rfl⟩ := h
  exact (congrArg StakingFrame.rewards (publishReg_frame ..)).trans
    ((transfer_keeps_rewards _ _ _ _ _ _ _ _ ht).trans (congrArg StakingFrame.rewards (lifecycle_frame _ _ hs)))

theorem claim_keeps_receipt (a x) {w v : World State} (h : (claim a x).run w = .ok ((),v))
    (key : Nat × Nat) (record : ClaimReceipt) (stored : w.fam.rewards.receipts key = some record) :
    v.fam.rewards.receipts key = some record := by
  obtain ⟨_,_,_,_,c,hc,_,hm,_⟩ := (claim_ok ..).mp h
  have he : key ≠ (c.binding.coordinates,c.receipt.sequence) := by
    rintro rfl
    rw [(observed_inputs _ _ _ _ hc).2.1] at stored
    contradiction
  rw [paid_keeps_rewards _ _ _ hm]
  simpa [saveClaim,Iroha.Isi.Asset.replace,he] using stored

theorem Step.keeps_receipt (h : Step w v) (key : Nat × Nat) (record : ClaimReceipt)
    (stored : w.fam.rewards.receipts key = some record) : v.fam.rewards.receipts key = some record := by
  obtain ⟨a,cmd,h⟩ := h
  cases cmd with
  | validator x =>
    rw [registration_keeps_rewards _ _ _ ((registerValidator_ok ..).mp h)]; exact stored
  | candidate x =>
    obtain ⟨_,_,_,_,_,hg⟩ := (registerCandidate_ok ..).mp h
    rw [registration_keeps_rewards _ _ _ hg]; exact stored
  | activate k =>
    obtain ⟨_,_,s,r,t,hs,_,ht,rfl⟩ := (activate_ok ..).mp h
    have eq := (activateAfter_frame _ _ _ _ ht).trans (lifecycle_frame _ _ hs)
    rw [show t.rewards = w.fam.rewards from congrArg StakingFrame.rewards eq]; exact stored
  | rebind x =>
    obtain ⟨_,_,s,r,t,hs,_,ht,rfl⟩ := (rebind_ok ..).mp h
    have eq := (rebindAfter_frame _ _ _ _ ht).trans (lifecycle_frame _ _ hs)
    rw [show t.rewards = w.fam.rewards from congrArg StakingFrame.rewards eq]; exact stored
  | exit k t =>
    obtain ⟨_,_,_,r,d,out,_,_,ht,rfl⟩ := (exit_ok ..).mp h
    have eq := exitAfter_frame _ _ _ _ _ _ ht
    rw [show out.rewards = w.fam.rewards from congrArg StakingFrame.rewards eq]; exact stored
  | bond x =>
    obtain ⟨_,_,_,_,s,b,m,hs,_,ht,rfl⟩ := (bond_ok ..).mp h
    have frame := storeShare_frame (setValidator m.fam (validatorKey x.key) b.validator) x.key b.share
    have r : (bondAfter m.fam x b).rewards = m.fam.rewards := congrArg StakingFrame.rewards frame
    rw [r,transfer_keeps_rewards _ _ _ _ _ _ _ _ ht]
    have e : s.rewards = w.fam.rewards := congrArg StakingFrame.rewards (lifecycle_frame _ _ hs)
    rw [e]; exact stored
  | schedule x =>
    obtain ⟨_,s,hs,_,c,_,rfl⟩ := (schedule_ok ..).mp h
    change s.rewards.receipts key = some record
    rw [show s.rewards = w.fam.rewards from congrArg StakingFrame.rewards (lifecycle_frame _ _ hs)]
    exact stored
  | finalize x =>
    obtain ⟨_,s,hs,_,u,m,out,_,ht,hp,rfl⟩ := (finalize_ok ..).mp h
    have eq := (prune_frame _ _ hp).trans (storeShare_frame ..)
    rw [show out.rewards = m.fam.rewards from congrArg StakingFrame.rewards eq,transfer_keeps_rewards _ _ _ _ _ _ _ _ ht]
    rw [show s.rewards = w.fam.rewards from congrArg StakingFrame.rewards (lifecycle_frame _ _ hs)]
    exact stored
  | slash x =>
    obtain ⟨_,s,hs,_,_,_,b,m,r,src,dst,rs,n,_,_,_,p,mid,_,ht,rfl⟩ := (slash_ok a x ..).mp h
    rw [show (publishSlash mid.fam x.key p).rewards = mid.fam.rewards from
      congrArg StakingFrame.rewards (publishSlash_frame ..),transfer_keeps_rewards _ _ _ _ _ _ _ _ ht]
    rw [show s.rewards = w.fam.rewards from congrArg StakingFrame.rewards (lifecycle_frame _ _ hs)]
    exact stored
  | claim x => exact claim_keeps_receipt a x h key record stored

theorem Reachable.keeps_receipt (h : Reachable initial v) (k : Nat × Nat) (record : ClaimReceipt)
    (stored : initial.fam.rewards.receipts k = some record) : v.fam.rewards.receipts k = some record := by
  induction h with
  | refl => exact stored
  | next _ step ih => exact step.keeps_receipt _ _ ih

theorem claim_receipt_persists (a x) {w v z : World State} (h : (claim a x).run w = .ok ((),v))
    (later : Reachable v z) : ∃ c, observedClaim w.fam w.ledger x = .ok c ∧
    z.fam.rewards.receipts (c.binding.coordinates,c.receipt.sequence) = some c.receipt := by
  obtain ⟨c,hc,_,hr,_⟩ := claim_consumes a x h
  exact ⟨c,hc,later.keeps_receipt _ _ hr⟩

end Iroha.Isi.Finance.Staking
