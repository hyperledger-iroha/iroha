import Iroha.Isi.Custody.SocialAssetMovement

/-! Social capability checks and actual numeric asset execution share one overlay. -/
namespace Iroha.Isi.Custody.Social.Full
open Joined (sub merge localLens assetLens)
open AssetMovement (Kind Encoding)
abbrev Tables := Joined.State Social.State

def loc (p : Prog Social.State α) : Prog Tables α := p.lift localLens
def social (w : World Tables) := sub localLens w
def numeric (w : World Tables) := sub assetLens w
def update (w : World Tables) (s : Social.State) : World Tables := {w with fam := {w.fam with localTables := s}}
def bump (f : Social.State → Social.State) : Prog Tables Unit := modifyFam fun s => {s with localTables := f s.localTables}

theorem loc_read {p : Prog Social.State α} {P : World Social.State → α → Prop}
    (hp : ∀ w x v, p.run w = .ok (x,v) ↔ P w x ∧ v = w) {w v : World Tables} {a : α} :
    (loc p).run w = .ok (a,v) ↔ P (social w) a ∧ v = w := by
  unfold loc; rw [Joined.lift_ok]
  constructor
  · rintro ⟨n,hn,rfl⟩
    obtain ⟨hg,rfl⟩ := (hp ..).1 hn
    exact ⟨hg,rfl⟩
  · rintro ⟨hg,rfl⟩
    exact ⟨_,(hp ..).2 ⟨hg,rfl⟩,rfl⟩

theorem promo_ok' {ctx w v} {u : Unit} : (loc (promo ctx)).run w = .ok (u,v) ↔ Promo ctx ∧ v = w := by
  apply loc_read (P := fun _ _ => Promo ctx); intros; isi_ok [promo,Promo]
theorem spec_ok' {cfg q w v} {u : Unit} : (loc (checkSpec cfg q)).run w = .ok (u,v) ↔ Spec cfg w.ledger q ∧ v = w := by
  exact loc_read (P := fun s _ => Spec cfg s.ledger q) (fun _ _ _ => spec_ok)
theorem recipient_ok' {ctx d uid w v a} : (loc (recipient ctx d uid)).run w = .ok (a,v) ↔
    Recipient ctx w.fam.localTables d uid a ∧ v = w := by
  apply loc_read (P := fun s x => Recipient ctx s.fam d uid x); intros; isi_ok [recipient,Recipient]
theorem count_ok' {ctx uid d w v} {u : Unit} : (loc (count ctx uid d)).run w = .ok (u,v) ↔
    currentDaily ctx w.fam.localTables uid < ctx.cfg.dailyClaims ∧
    (w.fam.localTables.claims d).getD 0 < ctx.cfg.bindingClaims ∧
    v = update w (updatedCounters ctx w.fam.localTables uid d) := by
  unfold loc; rw [Joined.lift_ok]; simp only [count_ok,sub,merge,localLens,update]; grind
theorem budget_ok' {ctx q w v} {u : Unit} : (loc (budget ctx q)).run w = .ok (u,v) ↔
    BudgetAllows ctx w.fam.localTables q ∧ v = update w (budgetAfter ctx w.fam.localTables q) := by
  unfold loc; rw [Joined.lift_ok]; simp only [budget_ok,sub,merge,localLens,update]; grind

def payment (enc : Encoding) (kind : Kind) (cfg : Config) (key : Key) (a dst : AccountId) (q : Nat) :
    Prog Tables Unit := do
  let w ← view
  let s := w.fam.localTables
  let src ← match kind with
    | .send => pure a
    | .reward => do
      require ((s.bindings key.digest).isSome && (q == cfg.reward || q == cfg.bonus)) .policy
      pure cfg.pool
    | .escrow => do
      let r ← expect (s.escrows key.digest) .notFound
      let bound := (s.bindings key.digest).bind fun b => s.accountFor b.uaid
      require (q == r.amount && (dst == r.sender || bound == some dst)) .policy
      pure cfg.escrow
  (AssetMovement.transfer enc kind key.digest a ⟨src,cfg.asset,.global⟩ ⟨dst,cfg.asset,.global⟩ q).lift assetLens

def Payer (kind : Kind) (c : Config) (key : Key) (a dst : AccountId) (q : Nat) (s : Social.State) : AccountId → Prop :=
  match kind with
  | .send => fun src => src = a
  | .reward => fun src => (s.bindings key.digest).isSome = true ∧ (q = c.reward ∨ q = c.bonus) ∧ src = c.pool
  | .escrow => fun src => ∃ r, s.escrows key.digest = some r ∧ q = r.amount ∧
    (dst = r.sender ∨ (s.bindings key.digest).bind (fun b => s.accountFor b.uaid) = some dst) ∧ src = c.escrow

def PaymentResult (enc : Encoding) (kind : Kind) (cfg : Config) (key : Key) (a dst : AccountId) (q : Nat)
    (w v : World Tables) : Prop :=
  ∃ src, Payer kind cfg key a dst q w.fam.localTables src ∧ ∃ n,
    AssetMovement.Moved enc kind key.digest a ⟨src,cfg.asset,.global⟩ ⟨dst,cfg.asset,.global⟩ q (numeric w) n ∧
    v = merge assetLens w n

theorem payment_ok' {enc kind cfg key a dst q w v} {u : Unit} :
    (payment enc kind cfg key a dst q).run w = .ok (u,v) ↔ PaymentResult enc kind cfg key a dst q w v := by
  cases kind <;> isi_ok [payment,PaymentResult,Payer,Joined.lift_ok,AssetMovement.transfer_ok,numeric]
  all_goals grind

theorem payment_within (enc kind cfg key a dst q) : (payment enc kind cfg key a dst q).Within Effects.transfers := by
  cases kind <;> unfold payment <;> effects [Prog.Within.lift assetLens (AssetMovement.transfer_within ..)]

theorem payment_social_frame {enc kind cfg key a dst q w v} (h : PaymentResult enc kind cfg key a dst q w v) :
    v.fam.localTables = w.fam.localTables := by obtain ⟨_,_,_,_,rfl⟩ := h; rfl

end Iroha.Isi.Custody.Social.Full
