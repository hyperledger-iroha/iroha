import Iroha.Isi.Custody.SocialMoves

/-! The three social entry points. Numeric movements use the projection in Movement pending
the shared transfer-policy state model. No complete-handler registrations depend on it. -/
namespace Iroha.Isi.Custody.Social

def activeBinding (ctx : Context) (s : State) (d : Nat) : Option Binding :=
  (s.bindings d).filter (fun b => b.following && ctx.now < b.expires)

def send (ctx : Context) (a : AccountId) (k : Key) (q : Nat) : Prog State Unit := do
  promo ctx
  require (q != 0) .policy
  checkSpec ctx.cfg q
  let w ← view
  match activeBinding ctx w.fam k.digest with
  | some b =>
    let dst ← recipient ctx k.digest b.uaid
    sendMove ctx k a dst q
    bonus ctx k a
  | none =>
    expectNone (w.fam.escrows k.digest) .alreadyExists
    sendMove ctx k a ctx.cfg.escrow q
    modifyFam fun s => {s with escrows := put s.escrows k.digest (some ⟨k,a,q,ctx.now⟩)}

def release (ctx : Context) (k : Key) (dst : AccountId) : Prog State Unit := do
  let w ← view
  match w.fam.escrows k.digest with
  | none => pure ()
  | some r =>
    escrowMove ctx k dst r.amount
    modifyFam fun s => {s with escrows := put s.escrows k.digest none}
    bonus ctx k r.sender

def claim (ctx : Context) (_a : AccountId) (k : Key) : Prog State Unit := do
  promo ctx
  let w ← view
  let b ← expect (w.fam.bindings k.digest) .notFound
  require b.following .policy
  require (ctx.now < b.expires) .policy
  let dst ← recipient ctx k.digest b.uaid
  count ctx b.uaid k.digest
  checkSpec ctx.cfg ctx.cfg.reward
  budget ctx ctx.cfg.reward
  rewardMove ctx k dst ctx.cfg.reward
  release ctx k dst

def cancel (ctx : Context) (a : AccountId) (k : Key) : Prog State Unit := do
  require (!ctx.cfg.halt) .policy
  let w ← view
  let r ← expect (w.fam.escrows k.digest) .notFound
  require (r.sender == a) .unauthorized
  escrowMove ctx k a r.amount
  modifyFam fun s => {s with escrows := put s.escrows k.digest none}

def Promo (ctx : Context) : Prop := ctx.cfg.halt = false ∧
  ctx.cfg.startTime.all (· ≤ ctx.now) = true ∧ ctx.cfg.endTime.all (ctx.now < ·) = true

def Recipient (ctx : Context) (s : State) (d uid : Nat) (a : AccountId) : Prop :=
  ctx.cfg.denyUaids.contains uid = false ∧ ctx.cfg.denyDigests.contains d = false ∧ s.accountFor uid = some a

def Sent (ctx : Context) (a : AccountId) (k : Key) (q : Nat) (w w' : World State) : Prop :=
  match activeBinding ctx w.fam k.digest with
  | some b => ∃ dst, Recipient ctx w.fam k.digest b.uaid dst ∧ ctx.encodeSend k.digest = true ∧
    ∃ l, Paid ctx "social-send" a dst q w.ledger l ∧ BonusResult ctx k a {w with ledger := l} w'
  | none => w.fam.escrows k.digest = none ∧ ctx.encodeSend k.digest = true ∧
    ∃ l, Paid ctx "social-send" a ctx.cfg.escrow q w.ledger l ∧ w' =
       {w with ledger := l, fam := {w.fam with escrows := put w.fam.escrows k.digest (some ⟨k,a,q,ctx.now⟩)}}

theorem send_ok (ctx a k q w w') : (send ctx a k q).run w = .ok ((),w') ↔
    Promo ctx ∧ q ≠ 0 ∧ Spec ctx.cfg w.ledger q ∧ Sent ctx a k q w w' := by
  cases hb : activeBinding ctx w.fam k.digest <;>
    isi_ok [send, Sent, Promo, Recipient, promo_ok, spec_ok, hb, recipient_ok, sendMove_ok,
      bonus_ok, bne_iff_ne]
  all_goals grind

def Released (ctx : Context) (k : Key) (dst : AccountId) (w w' : World State) : Prop :=
  match w.fam.escrows k.digest with
  | none => w' = w
  | some r => ReleaseAllowed ctx w.fam k dst r.amount ∧
    ∃ l, Paid ctx "social-escrow" ctx.cfg.escrow dst r.amount w.ledger l ∧
      BonusResult ctx k r.sender ⟨l,w.authz,{w.fam with escrows := put w.fam.escrows k.digest none}⟩ w'

theorem release_ok {ctx k dst w w'} {u : Unit} :
    (release ctx k dst).run w = .ok (u,w') ↔ Released ctx k dst w w' := by
  cases u
  cases h : w.fam.escrows k.digest <;> isi_ok [release, Released, h, escrowMove_ok, bonus_ok]
  all_goals grind

def Claimed (ctx : Context) (k : Key) (w w' : World State) : Prop :=
  ∃ b, w.fam.bindings k.digest = some b ∧ b.following = true ∧ ctx.now < b.expires ∧
  ∃ dst, Recipient ctx w.fam k.digest b.uaid dst ∧
    currentDaily ctx w.fam b.uaid < ctx.cfg.dailyClaims ∧ (w.fam.claims k.digest).getD 0 < ctx.cfg.bindingClaims ∧
    Spec ctx.cfg w.ledger ctx.cfg.reward ∧
    let s := updatedCounters ctx w.fam b.uaid k.digest
    BudgetAllows ctx s ctx.cfg.reward ∧
    let s' := budgetAfter ctx s ctx.cfg.reward
    RewardAllowed ctx s' k dst ctx.cfg.reward ∧
    ∃ l, Paid ctx "social-reward" ctx.cfg.pool dst ctx.cfg.reward w.ledger l ∧
      Released ctx k dst ⟨l,w.authz,s'⟩ w'

theorem claim_ok (ctx a k w w') : (claim ctx a k).run w = .ok ((),w') ↔ Promo ctx ∧ Claimed ctx k w w' := by
  isi_ok [claim, Promo, Claimed, Recipient, promo_ok, recipient_ok, count_ok, spec_ok, budget_ok,
    rewardMove_ok, release_ok]
  all_goals grind

theorem cancel_ok (ctx a k w w') : (cancel ctx a k).run w = .ok ((),w') ↔
    ctx.cfg.halt = false ∧ ∃ r, w.fam.escrows k.digest = some r ∧ r.sender = a ∧
      ReleaseAllowed ctx w.fam k a r.amount ∧ ∃ l, Paid ctx "social-escrow" ctx.cfg.escrow a r.amount w.ledger l ∧
        w' = {w with ledger := l, fam := {w.fam with escrows := put w.fam.escrows k.digest none}} := by
  isi_ok [cancel, escrowMove_ok]
  all_goals grind

theorem send_within (ctx a k q) : (send ctx a k q).Within Effects.transfers := by
  unfold send promo checkSpec recipient sendMove; effects [bonus_within,kernelMove_within rfl]

theorem release_within {ctx k dst} : (release ctx k dst).Within Effects.transfers := by
  unfold release escrowMove; effects [bonus_within,kernelMove_within rfl]

theorem claim_within (ctx a k) : (claim ctx a k).Within Effects.transfers := by
  unfold claim promo recipient count checkSpec rewardMove
  effects [budget_within,release_within,kernelMove_within rfl]

theorem cancel_within (ctx a k) : (cancel ctx a k).Within Effects.transfers := by
  unfold cancel escrowMove; effects [kernelMove_within rfl]

theorem cancel_one_shot {ctx a k w w'} (h : (cancel ctx a k).run w = .ok ((),w')) :
    (∃ r, w.fam.escrows k.digest = some r ∧ r.sender = a) ∧
    w'.fam.escrows k.digest = none := by
  obtain ⟨_,r,hr,ha,_,l,_,rfl⟩ := (cancel_ok ..).1 h
  exact ⟨⟨r,hr,ha⟩,by simp⟩

theorem claim_submitter_independent (ctx a b k w) :
    (claim ctx a k).run w = (claim ctx b k).run w := rfl

end Iroha.Isi.Custody.Social
