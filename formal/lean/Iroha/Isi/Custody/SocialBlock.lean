import Iroha.Isi.Custody.SocialWitness

/-! The social handler's block clock and the numeric policy clock come from the same overlay.
The projected kernel and encoding fields in the diagnostic Context are unused by these calls. -/
namespace Iroha.Isi.Custody.Social.Block
open Full (Tables)
open AssetMovement (Encoding)

def atBlock (ctx : Context) (w : World Tables) : Context := {ctx with now := w.fam.numeric.retail.nowMs}

def send (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) (q : Nat) : Prog Tables Unit :=
  .view fun w => Full.send enc (atBlock ctx w) a k q

def claim (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) : Prog Tables Unit :=
  .view fun w => Full.claim enc (atBlock ctx w) a k

def cancel (enc : Encoding) (ctx : Context) (a : AccountId) (k : Key) : Prog Tables Unit :=
  Full.cancel enc ctx a k

theorem send_ok (enc ctx a k q w v) : (send enc ctx a k q).run w = .ok ((),v) ↔
    Promo (atBlock ctx w) ∧ q ≠ 0 ∧ Spec ctx.cfg w.ledger q ∧ Full.Sent enc (atBlock ctx w) a k q w v :=
  Full.send_ok ..

theorem claim_ok (enc ctx a k w v) : (claim enc ctx a k).run w = .ok ((),v) ↔
    Promo (atBlock ctx w) ∧ Full.Claimed enc (atBlock ctx w) k w v := Full.claim_ok ..

theorem cancel_ok (enc ctx a k w v) : (cancel enc ctx a k).run w = .ok ((),v) ↔
    ctx.cfg.halt = false ∧ ∃ r, w.fam.localTables.escrows k.digest = some r ∧ r.sender = a ∧
    ∃ n, Full.PaymentResult enc .escrow ctx.cfg k r.sender a r.amount w n ∧
      v = Full.update n {n.fam.localTables with escrows := put n.fam.localTables.escrows k.digest none} := Full.cancel_ok ..

theorem send_within (enc ctx a k q) : (send enc ctx a k q).Within Effects.transfers := fun _ => Full.send_within .. 
theorem claim_within (enc ctx a k) : (claim enc ctx a k).Within Effects.transfers := fun _ => Full.claim_within ..
theorem cancel_within (enc ctx a k) : (cancel enc ctx a k).Within Effects.transfers := Full.cancel_within ..

theorem send_source {enc ctx a k q w v} (h : (send enc ctx a k q).run w = .ok ((),v)) :
    ∃ dst n, AssetMovement.Moved enc .send k.digest a ⟨a,ctx.cfg.asset,.global⟩ ⟨dst,ctx.cfg.asset,.global⟩ q (Full.numeric w) n :=
  Full.send_source (ctx := atBlock ctx w) h

theorem claim_permissionless (a : AccountId) : ∃ v,
    (claim Full.Witness.encoding Full.Witness.context a Full.Witness.key).run Full.Witness.concreteStart = .ok ((),v) ∧
    Full.Witness.paid v = true := Full.Witness.concrete_delivers a

theorem cancel_authority {enc ctx a k w v} (h : (cancel enc ctx a k).run w = .ok ((),v)) :
    ∃ r, w.fam.localTables.escrows k.digest = some r ∧ r.sender = a ∧ v.fam.localTables.escrows k.digest = none :=
  Full.cancel_authority h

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

theorem Step.toFull {w v} (h : Step w v) : Full.Step w v := by
  cases h with
  | sending h => exact .sending (ctx := atBlock _ w) h
  | claiming h => exact .claiming (ctx := atBlock _ w) h
  | cancelling h => exact .cancelling h

inductive Reach (w : World Tables) : World Tables → Prop where
  | initial : Reach w w
  | next : Reach w v → Step v t → Reach w t

theorem bonus_reachable {w v} (h : Reach w v) {id : Nat} (hb : w.fam.localTables.paidBonus id = some true) :
    v.fam.localTables.paidBonus id = some true := by
  induction h with
  | initial => exact hb
  | next _ hs ih => exact Full.bonus_step hs.toFull ih

end Iroha.Isi.Custody.Social.Block
