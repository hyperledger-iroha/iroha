import Iroha.Isi.Custody.SocialAssetPayout

/-! Three social handlers composed with the typed numeric asset-model transfer rather than a
balance-only projection. All three inherit the maintenance/alignment domain of Asset.Numeric. -/
namespace Iroha.Isi.Custody.Social.Full
open AssetMovement (Encoding)

def send (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) (q : Nat) : Prog Tables Unit := do
  loc (promo ctx)
  require (q != 0) .policy
  loc (checkSpec ctx.cfg q)
  let w ← view
  match activeBinding ctx w.fam.localTables k.digest with
  | some b =>
    let dst ← loc (recipient ctx k.digest b.uaid)
    payment enc .send ctx.cfg k a dst q
    bonus enc ctx k a
  | none =>
    expectNone (w.fam.localTables.escrows k.digest) .alreadyExists
    payment enc .send ctx.cfg k a ctx.cfg.escrow q
    bump fun s => {s with escrows := put s.escrows k.digest (some ⟨k,a,q,ctx.now⟩)}

def claim (enc : Encoding) (ctx : Context) (_a : AccountId) (k : Key) : Prog Tables Unit := do
  loc (promo ctx)
  let w ← view
  let b ← expect (w.fam.localTables.bindings k.digest) .notFound
  require b.following .policy
  require (ctx.now < b.expires) .policy
  let dst ← loc (recipient ctx k.digest b.uaid)
  loc (count ctx b.uaid k.digest)
  loc (checkSpec ctx.cfg ctx.cfg.reward)
  loc (budget ctx ctx.cfg.reward)
  payment enc .reward ctx.cfg k ctx.cfg.pool dst ctx.cfg.reward
  release enc ctx k dst

def cancel (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) : Prog Tables Unit := do
  require (!ctx.cfg.halt) .policy
  let w ← view
  let r ← expect (w.fam.localTables.escrows k.digest) .notFound
  require (r.sender == a) .unauthorized
  payment enc .escrow ctx.cfg k r.sender a r.amount
  bump fun s => {s with escrows := put s.escrows k.digest none}

def Sent (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) (q : Nat) (w v : World Tables) : Prop :=
  match activeBinding ctx w.fam.localTables k.digest with
  | some b => ∃ dst, Recipient ctx w.fam.localTables k.digest b.uaid dst ∧
    ∃ n, PaymentResult enc .send ctx.cfg k a dst q w n ∧ Bonus enc ctx k a n v
  | none => w.fam.localTables.escrows k.digest = none ∧ ∃ n, PaymentResult enc .send ctx.cfg k a ctx.cfg.escrow q w n ∧
    v = update n {n.fam.localTables with escrows := put n.fam.localTables.escrows k.digest (some ⟨k,a,q,ctx.now⟩)}

theorem send_ok (enc ctx a k q w v) : (send enc ctx a k q).run w = .ok ((),v) ↔
    Promo ctx ∧ q ≠ 0 ∧ Spec ctx.cfg w.ledger q ∧ Sent enc ctx a k q w v := by
  cases h : activeBinding ctx w.fam.localTables k.digest <;>
    isi_ok [send,Sent,h,promo_ok',spec_ok',recipient_ok',payment_ok',bonus_ok',bump,update,bne_iff_ne]
  all_goals grind

def Claimed (enc : Encoding) (ctx : Context) (k : Key) (w v : World Tables) : Prop :=
  let s := w.fam.localTables
  ∃ b, s.bindings k.digest = some b ∧ b.following = true ∧ ctx.now < b.expires ∧
  ∃ dst, Recipient ctx s k.digest b.uaid dst ∧ currentDaily ctx s b.uaid < ctx.cfg.dailyClaims ∧
    (s.claims k.digest).getD 0 < ctx.cfg.bindingClaims ∧ Spec ctx.cfg w.ledger ctx.cfg.reward ∧
    let c := updatedCounters ctx s b.uaid k.digest
    BudgetAllows ctx c ctx.cfg.reward ∧ ∃ n,
      PaymentResult enc .reward ctx.cfg k ctx.cfg.pool dst ctx.cfg.reward (update w (budgetAfter ctx c ctx.cfg.reward)) n ∧
      ReleaseResult enc ctx k dst n v

theorem claim_ok (enc ctx a k w v) : (claim enc ctx a k).run w = .ok ((),v) ↔
    Promo ctx ∧ Claimed enc ctx k w v := by
  isi_ok [claim,Claimed,promo_ok',recipient_ok',count_ok',update,spec_ok',budget_ok',payment_ok',release_ok']
  all_goals grind

theorem cancel_ok (enc ctx a k w v) : (cancel enc ctx a k).run w = .ok ((),v) ↔
    ctx.cfg.halt = false ∧ ∃ r, w.fam.localTables.escrows k.digest = some r ∧ r.sender = a ∧
    ∃ n, PaymentResult enc .escrow ctx.cfg k r.sender a r.amount w n ∧
      v = update n {n.fam.localTables with escrows := put n.fam.localTables.escrows k.digest none} := by
  isi_ok [cancel,payment_ok',bump,update]
  all_goals grind

theorem send_within (enc ctx a k q) : (send enc ctx a k q).Within Effects.transfers := by
  unfold send bump; effects [promo_within,spec_within,recip_within,payment_within,bonus_within']

theorem claim_within (enc ctx a k) : (claim enc ctx a k).Within Effects.transfers := by
  unfold claim
  effects [promo_within,recip_within,count_within,spec_within,Prog.Within.lift Joined.localLens budget_within,
    payment_within,release_within']

theorem cancel_within (enc ctx a k) : (cancel enc ctx a k).Within Effects.transfers := by
  unfold cancel bump; effects [payment_within]

theorem cancel_authority {enc ctx a k w v} (h : (cancel enc ctx a k).run w = .ok ((),v)) :
    ∃ r, w.fam.localTables.escrows k.digest = some r ∧ r.sender = a ∧ v.fam.localTables.escrows k.digest = none := by
  obtain ⟨_,r,hr,ha,n,_,rfl⟩ := (cancel_ok ..).1 h
  exact ⟨r,hr,ha,by simp [update]⟩

theorem send_source {enc ctx a k q w v} (h : (send enc ctx a k q).run w = .ok ((),v)) :
    ∃ dst n, AssetMovement.Moved enc .send k.digest a ⟨a,ctx.cfg.asset,.global⟩ ⟨dst,ctx.cfg.asset,.global⟩
      q (numeric w) n := by
  obtain ⟨_,_,_,hs⟩ := (send_ok ..).1 h; unfold Sent at hs; split at hs
  · obtain ⟨dst,_,_,⟨_,rfl,n,hm,_⟩,_⟩ := hs; exact ⟨dst,n,hm⟩
  · obtain ⟨_,_,⟨_,rfl,n,hm,_⟩,_⟩ := hs; exact ⟨_,n,hm⟩

theorem claim_permissionless (enc ctx k w v) (guards : Promo ctx ∧ Claimed enc ctx k w v) (a : AccountId) :
    (claim enc ctx a k).run w = .ok ((),v) := (claim_ok ..).2 guards

theorem send_conserves {enc ctx a k q w v} (h : (send enc ctx a k q).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (send_within ..).supply_eq rfl rfl rfl h

theorem claim_conserves {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (claim_within ..).supply_eq rfl rfl rfl h

theorem cancel_conserves {enc ctx a k w v} (h : (cancel enc ctx a k).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (cancel_within ..).supply_eq rfl rfl rfl h

inductive Step : World Tables → World Tables → Prop where
  | sending (h : (send enc ctx a k q).run w = .ok ((),v)) : Step w v
  | claiming (h : (claim enc ctx a k).run w = .ok ((),v)) : Step w v
  | cancelling (h : (cancel enc ctx a k).run w = .ok ((),v)) : Step w v

theorem bonus_step {w v} (h : Step w v) {id : Nat} (hb : w.fam.localTables.paidBonus id = some true) :
    v.fam.localTables.paidBonus id = some true := by
  cases h with
  | sending hs =>
    obtain ⟨_,_,_,h⟩ := (send_ok ..).1 hs; unfold Sent at h; split at h
    · obtain ⟨_,_,_,hp,hr⟩ := h; exact bonus_kept hr (by simpa [payment_social_frame hp] using hb)
    · obtain ⟨_,_,hp,rfl⟩ := h; simpa [update,payment_social_frame hp] using hb
  | claiming hc =>
    obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,hp,h⟩ := (claim_ok ..).1 hc
    apply release_kept h
    simpa [payment_social_frame hp,update,updatedCounters] using hb
  | cancelling hc =>
    obtain ⟨_,_,_,_,_,hp,rfl⟩ := (cancel_ok ..).1 hc
    simpa [update,payment_social_frame hp] using hb

inductive Reach (w : World Tables) : World Tables → Prop where
  | refl : Reach w w
  | next : Reach w v → Step v t → Reach w t

theorem bonus_reachable {w v} (h : Reach w v) {id : Nat} (hb : w.fam.localTables.paidBonus id = some true) :
    v.fam.localTables.paidBonus id = some true := by
  induction h with
  | refl => exact hb
  | next _ hs ih => exact bonus_step hs ih

end Iroha.Isi.Custody.Social.Full
