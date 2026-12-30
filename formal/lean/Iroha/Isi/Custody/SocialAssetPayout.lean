import Iroha.Isi.Custody.SocialAssetPayment

/-! Bonus and pending escrow delivery with the asset family's maintenance and transcript state.
Budget updates occur before the reward movement, escrow deletion before the optional bonus. -/
namespace Iroha.Isi.Custody.Social.Full
open AssetMovement (Encoding)

def bonus (enc : Encoding) (ctx : Context) (key : Key) (dst : AccountId) : Prog Tables Unit := do
  let w ← view
  if (w.fam.localTables.paidBonus key.digest).getD false || ctx.cfg.bonus == 0 then pure () else
    loc (checkSpec ctx.cfg ctx.cfg.bonus)
    loc (budget ctx ctx.cfg.bonus)
    payment enc .reward ctx.cfg key ctx.cfg.pool dst ctx.cfg.bonus
    bump fun s => {s with paidBonus := put s.paidBonus key.digest (some true)}

def Bonus (enc : Encoding) (ctx : Context) (k : Key) (dst : AccountId) (w v : World Tables) : Prop :=
  let s := w.fam.localTables
  if (s.paidBonus k.digest).getD false || ctx.cfg.bonus == 0 then v = w else
  Spec ctx.cfg w.ledger ctx.cfg.bonus ∧ BudgetAllows ctx s ctx.cfg.bonus ∧
    ∃ n, PaymentResult enc .reward ctx.cfg k ctx.cfg.pool dst ctx.cfg.bonus (update w (budgetAfter ctx s ctx.cfg.bonus)) n ∧
      v = update n {n.fam.localTables with paidBonus := put n.fam.localTables.paidBonus k.digest (some true)}

theorem bonus_ok' {enc ctx k dst w v} {u : Unit} : (bonus enc ctx k dst).run w = .ok (u,v) ↔ Bonus enc ctx k dst w v := by
  cases u; isi_ok [bonus,Bonus]; split <;> isi_ok [spec_ok',budget_ok',payment_ok',bump,update]
  all_goals grind

def release (enc : Encoding) (ctx : Context) (k : Key) (dst : AccountId) : Prog Tables Unit := do
  let w ← view
  match w.fam.localTables.escrows k.digest with
  | none => pure ()
  | some r =>
    payment enc .escrow ctx.cfg k r.sender dst r.amount
    bump fun s => {s with escrows := put s.escrows k.digest none}
    bonus enc ctx k r.sender

def ReleaseResult (enc : Encoding) (ctx : Context) (k : Key) (dst : AccountId) (w v : World Tables) : Prop :=
  match w.fam.localTables.escrows k.digest with
  | none => v = w
  | some r => ∃ n, PaymentResult enc .escrow ctx.cfg k r.sender dst r.amount w n ∧
      Bonus enc ctx k r.sender (update n {n.fam.localTables with escrows := put n.fam.localTables.escrows k.digest none}) v

theorem release_ok' {enc ctx k dst w v} {u : Unit} :
    (release enc ctx k dst).run w = .ok (u,v) ↔ ReleaseResult enc ctx k dst w v := by
  cases u; cases h : w.fam.localTables.escrows k.digest <;>
    isi_ok [release,ReleaseResult,h,bump,bonus_ok',payment_ok',update]
  all_goals grind

theorem promo_within (ctx) : (loc (promo ctx)).Within Effects.transfers :=
  Prog.Within.lift _ (by unfold promo; effects)
theorem spec_within (cfg q) : (loc (checkSpec cfg q)).Within Effects.transfers :=
  Prog.Within.lift _ (by unfold checkSpec; effects)
theorem recip_within (ctx d uid) : (loc (recipient ctx d uid)).Within Effects.transfers :=
  Prog.Within.lift _ (by unfold recipient; effects)
theorem count_within (ctx uid d) : (loc (count ctx uid d)).Within Effects.transfers :=
  Prog.Within.lift _ (by unfold count; effects)
theorem bonus_within' (enc ctx k dst) : (bonus enc ctx k dst).Within Effects.transfers := by
  unfold bonus bump
  effects [spec_within,Prog.Within.lift Joined.localLens budget_within,payment_within]
theorem release_within' (enc ctx k dst) : (release enc ctx k dst).Within Effects.transfers := by
  unfold release bump; effects [payment_within,bonus_within']

@[simp] theorem budget_bonus_frame (ctx s q) : (budgetAfter ctx s q).paidBonus = s.paidBonus := by
  unfold budgetAfter; split <;> rfl

theorem bonus_kept {enc ctx k a w v} (h : Bonus enc ctx k a w v) {d : Nat}
    (old : w.fam.localTables.paidBonus d = some true) : v.fam.localTables.paidBonus d = some true := by
  dsimp only [Bonus] at h; split at h
  · rw [h]; exact old
  · obtain ⟨_,_,_,hp,rfl⟩ := h
    simp [update,put,payment_social_frame hp,old]

theorem release_kept {enc ctx k a w v} (h : ReleaseResult enc ctx k a w v) {d : Nat}
    (old : w.fam.localTables.paidBonus d = some true) : v.fam.localTables.paidBonus d = some true := by
  unfold ReleaseResult at h; split at h
  · rw [h]; exact old
  · obtain ⟨_,hp,hb⟩ := h; apply bonus_kept hb
    simpa [update,payment_social_frame hp] using old

end Iroha.Isi.Custody.Social.Full
