import Iroha.Isi.Finance.StakingMovement

/-! The incoming reserve check covers the new stake reserve plus reserved fees. Releasing
retained principal decreases both the validator's liability and its asset-wide reserve. -/
namespace Iroha.Isi.Finance.Staking

theorem deposit_ok (a k src dst q ds g) (w v : World State) :
    (transfer .deposit a k src dst q ds g).run w = .ok ((),v) ↔
    authorizeMovement w.fam w.ledger .deposit a k src dst q ds = .ok () ∧
    ∃ binding p m held reserve n,
      w.fam.transferBinding Leg.deposit.tag (movementPayload .deposit k src dst q ds) = some binding ∧
      (prepare .deposit a src dst q g).run w = .ok (p,m) ∧
      heldChange m.fam k p.destination q true = .ok (held,reserve) ∧
      Iroha.Isi.Asset.Numeric.reserveFloor (setHeld m.fam k p.destination held reserve).numeric.custody
        m.ledger p.destination p.delta.afterDestination = .ok () ∧
      (takeMovement .deposit a binding p).run m = .ok ((),n) ∧
      v = {n with fam := setHeld n.fam k p.destination held reserve} := by
  isi_ok [transfer,movementPayload,readResult_ok,ite_true,ite_false,reduceCtorEq]
  constructor
  · rintro ⟨⟨⟨⟩,ha⟩,b,hb,p,m,hp,⟨held,reserve⟩,hh,⟨⟨⟩,hf⟩,⟨⟩,n,ht,hv⟩
    exact ⟨ha,b,hb,p,m,hp,held,reserve,hh,hf,n,ht,hv⟩
  · rintro ⟨ha,b,hb,p,m,hp,held,reserve,hh,hf,n,ht,hv⟩
    exact ⟨⟨(),ha⟩,b,hb,p,m,hp,(held,reserve),hh,⟨(),hf⟩,(),n,ht,hv⟩

theorem debit_ok (leg a k src dst q ds g) (hn : leg ≠ .deposit) (w v : World State) :
    (transfer leg a k src dst q ds g).run w = .ok ((),v) ↔
    authorizeMovement w.fam w.ledger leg a k src dst q ds = .ok () ∧
    ∃ binding held reserve p m,
      w.fam.transferBinding leg.tag (movementPayload leg k src dst q ds) = some binding ∧
      heldChange w.fam k src q false = .ok (held,reserve) ∧
      (prepare leg a src dst q false).run {w with fam := setHeld w.fam k src held reserve} = .ok (p,m) ∧
      (takeMovement leg a binding p).run m = .ok ((),v) := by
  cases leg <;> simp_all only [ne_eq,not_true_eq_false]
  all_goals
    isi_ok [transfer,movementPayload,readResult_ok,ite_true,ite_false,reduceCtorEq]
    constructor
    · rintro ⟨⟨⟨⟩,ha⟩,b,hb,⟨held,reserve⟩,hh,p,m,hp,ht⟩
      exact ⟨ha,b,hb,held,reserve,hh,p,m,hp,ht⟩
    · rintro ⟨ha,b,hb,held,reserve,hh,p,m,hp,ht⟩
      exact ⟨⟨(),ha⟩,b,hb,(held,reserve),hh,p,m,hp,ht⟩

def PositiveCustody (s : State) : Prop :=
  ∀ k asset n, s.custody k = some (asset,n) → n > 0

theorem setHeld_positive (s : State) (k asset held reserved) (h : PositiveCustody s) :
    PositiveCustody (setHeld s k asset held reserved) := by
  intro i d q hi
  by_cases hk : i = k
  · subst i
    by_cases hq : held = 0 <;> simp_all [setHeld,Iroha.Isi.Asset.replace] <;> omega
  · have := h i d q
    simp_all [setHeld,Iroha.Isi.Asset.replace]

structure StakingFrame where
  custody : VKey → Option (AssetKey × Nat)
  rewards : Rewards

def State.stakingFrame (s : State) : StakingFrame := ⟨s.custody,s.rewards⟩

theorem lift_keeps_frame (p : Prog Iroha.Isi.Asset.Numeric.State α) (w v : World State) (a : α)
    (h : (p.lift numericLens).run w = .ok (a,v)) : v.fam.stakingFrame = w.fam.stakingFrame := by
  rw [Prog.run_lift] at h
  split at h <;> cases h <;> rfl

theorem prepare_keeps_frame (leg a src dst q g) {w v : World State} {p}
    (h : (prepare leg a src dst q g).run w = .ok (p,v)) : v.fam.stakingFrame = w.fam.stakingFrame := by
  cases leg <;> cases g <;>
    simp only [prepare,beq_iff_eq,ite_true,ite_false,reduceCtorEq,pure_ok_iff,bind_ok_iff,view_ok_iff,require_ok_iff,readResult_ok] at h
  all_goals
    grind [lift_keeps_frame]

theorem take_keeps_frame (leg a b p) {w v : World State}
    (h : (takeMovement leg a b p).run w = .ok ((),v)) : v.fam.stakingFrame = w.fam.stakingFrame := by
  simp only [takeMovement,bind_ok_iff,view_ok_iff,require_ok_iff,expect_ok_iff] at h
  grind [lift_keeps_frame]

theorem lift_keeps_custody (p : Prog Iroha.Isi.Asset.Numeric.State α) (w v : World State) (a : α)
    (h : (p.lift numericLens).run w = .ok (a,v)) : v.fam.custody = w.fam.custody :=
  congrArg StakingFrame.custody (lift_keeps_frame p w v a h)

theorem prepare_keeps_custody (leg a src dst q g) {w v : World State} {p}
    (h : (prepare leg a src dst q g).run w = .ok (p,v)) : v.fam.custody = w.fam.custody :=
  congrArg StakingFrame.custody (prepare_keeps_frame leg a src dst q g h)

theorem take_keeps_custody (leg a b p) {w v : World State}
    (h : (takeMovement leg a b p).run w = .ok ((),v)) : v.fam.custody = w.fam.custody :=
  congrArg StakingFrame.custody (take_keeps_frame leg a b p h)

theorem transfer_positive (leg a k src dst q ds g) {w v : World State} (hw : PositiveCustody w.fam)
    (h : (transfer leg a k src dst q ds g).run w = .ok ((),v)) : PositiveCustody v.fam := by
  by_cases hd : leg = .deposit
  · subst leg
    obtain ⟨_,b,p,m,held,r,n,_,hp,_,_,ht,rfl⟩ := (deposit_ok ..).mp h
    apply setHeld_positive
    unfold PositiveCustody
    rw [take_keeps_custody _ _ _ _ ht,prepare_keeps_custody _ _ _ _ _ _ hp]
    exact hw
  · obtain ⟨_,b,held,r,p,m,_,_,hp,ht⟩ := (debit_ok leg a k src dst q ds g hd ..).mp h
    unfold PositiveCustody
    rw [take_keeps_custody _ _ _ _ ht,prepare_keeps_custody _ _ _ _ _ _ hp]
    exact setHeld_positive _ _ _ _ _ hw

end Iroha.Isi.Finance.Staking
