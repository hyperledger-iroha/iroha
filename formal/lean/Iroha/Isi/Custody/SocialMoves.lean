import Iroha.Isi.Custody.SocialBudget

/-! Success equations for the social family's balance projection and optional bonus. -/
namespace Iroha.Isi.Custody.Social

def Paid (ctx : Context) (cls : String) (a b : AccountId) (q : Nat) (l v : Ledger) : Prop :=
  q ≠ 0 ∧ ∃ i j, ctx.kernel.route ctx.cfg.asset a b = some (i,j) ∧
    let src := AssetKey.mk a ctx.cfg.asset i
    let dst := AssetKey.mk b ctx.cfg.asset j
    ctx.kernel.admits cls src dst q = true ∧ l.move src dst q = .ok v

theorem payment_ok {ctx cls a b q w w'} {u : Unit} :
    (kernelMove ctx.kernel cls ctx.cfg.asset a b q : Prog State Unit).run w = .ok (u,w') ↔
      ∃ l, Paid ctx cls a b q w.ledger l ∧ w' = {w with ledger := l} := by
  rw [kernelMove_ok_iff]; unfold Paid; grind

def Spec (cfg : Config) (l : Ledger) (q : Nat) : Prop :=
  ∃ sp, l.spec cfg.asset = some sp ∧ sp.admits q = true

theorem spec_ok {cfg q w w'} {u : Unit} :
    (checkSpec cfg q).run w = .ok (u,w') ↔ Spec cfg w.ledger q ∧ w' = w := by
  isi_ok [checkSpec, Spec]
  grind

theorem promo_ok {ctx w w'} {u : Unit} : (promo ctx).run w = .ok (u,w') ↔
    ctx.cfg.halt = false ∧ ctx.cfg.startTime.all (· ≤ ctx.now) = true ∧
    ctx.cfg.endTime.all (ctx.now < ·) = true ∧ w' = w := by isi_ok [promo]

theorem recipient_ok {ctx d uid a w w'} : (recipient ctx d uid).run w = .ok (a,w') ↔
    ctx.cfg.denyUaids.contains uid = false ∧ ctx.cfg.denyDigests.contains d = false ∧
    w.fam.accountFor uid = some a ∧ w' = w := by isi_ok [recipient]

theorem sendMove_ok {ctx k a b q w w'} {u : Unit} :
    (sendMove ctx k a b q).run w = .ok (u,w') ↔ ctx.encodeSend k.digest = true ∧
      ∃ l, Paid ctx "social-send" a b q w.ledger l ∧ w' = {w with ledger := l} := by
  isi_ok [sendMove, payment_ok]

def RewardAllowed (ctx : Context) (s : State) (key : Key) (dst : AccountId) (q : Nat) : Prop :=
  (s.bindings key.digest).isSome = true ∧ (q = ctx.cfg.reward ∨ q = ctx.cfg.bonus) ∧
  ctx.encodePayout key.digest ctx.cfg.asset dst q = true

theorem rewardMove_ok {ctx key dst q w w'} {u : Unit} :
    (rewardMove ctx key dst q).run w = .ok (u,w') ↔ RewardAllowed ctx w.fam key dst q ∧
    ∃ l, Paid ctx "social-reward" ctx.cfg.pool dst q w.ledger l ∧ w' = {w with ledger := l} := by
  isi_ok [rewardMove, payment_ok, RewardAllowed]

def ReleaseAllowed (ctx : Context) (s : State) (key : Key) (dst : AccountId) (q : Nat) : Prop :=
  ∃ r, s.escrows key.digest = some r ∧ q = r.amount ∧ (dst = r.sender ∨
    (s.bindings key.digest).bind (fun b => s.accountFor b.uaid) = some dst) ∧
    ctx.encodePayout key.digest ctx.cfg.asset dst q = true

theorem escrowMove_ok {ctx key dst q w w'} {u : Unit} :
    (escrowMove ctx key dst q).run w = .ok (u,w') ↔ ReleaseAllowed ctx w.fam key dst q ∧
    ∃ l, Paid ctx "social-escrow" ctx.cfg.escrow dst q w.ledger l ∧ w' = {w with ledger := l} := by
  isi_ok [escrowMove, payment_ok, ReleaseAllowed]
  grind

def BonusResult (ctx : Context) (k : Key) (sender : AccountId) (w w' : World State) : Prop :=
  if (w.fam.paidBonus k.digest).getD false || ctx.cfg.bonus == 0 then w' = w else
  let s := budgetAfter ctx w.fam ctx.cfg.bonus
  Spec ctx.cfg w.ledger ctx.cfg.bonus ∧ BudgetAllows ctx w.fam ctx.cfg.bonus ∧
  RewardAllowed ctx s k sender ctx.cfg.bonus ∧ ∃ l,
    Paid ctx "social-reward" ctx.cfg.pool sender ctx.cfg.bonus w.ledger l ∧
    w' = {w with ledger := l, fam := {s with paidBonus := put s.paidBonus k.digest (some true)}}

theorem bonus_ok {ctx k a w w'} {u : Unit} :
    (bonus ctx k a).run w = .ok (u,w') ↔ BonusResult ctx k a w w' := by
  cases u
  isi_ok [bonus, BonusResult]
  split <;>
    isi_ok [spec_ok, budget_ok, rewardMove_ok]
  all_goals grind

end Iroha.Isi.Custody.Social
