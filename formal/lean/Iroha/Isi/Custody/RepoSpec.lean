import Iroha.Isi.Custody.RepoPreparation

/-! Exact success conditions for both repo capability constructors. -/
namespace Iroha.Isi.Custody.Repo
open Settlement (BusinessId selectSource)

def accountsExist (t : Terms) (l : Ledger) : Prop :=
  l.account t.initiator ∧ l.account t.counterparty ∧ t.custodian.all l.account

def initiation (e : Encoding) (a : AccountId) (t : Terms) (tm : Nat) (w : World State) (p : Plan) : Prop :=
  let id := (⟨t.initiator,t.id⟩ : BusinessId)
  a = t.initiator ∧ t.initiator ≠ t.counterparty ∧ t.custodian ≠ some t.initiator ∧
    t.custodian ≠ some t.counterparty ∧ t.cashDef ≠ t.collateralDef ∧ t.principal ≠ 0 ∧ t.collateral ≠ 0 ∧
    t.haircutBps ≤ 10000 ∧ accountsExist t w.ledger ∧ w.fam.agreements t.id = none ∧
    ∃ now, blockTime tm = some now ∧ now < t.maturity ∧
      ∃ cs, w.ledger.spec t.cashDef = some cs ∧ cs.admits t.principal ∧
      ∃ ks, w.ledger.spec t.collateralDef = some ks ∧ ks.admits t.collateral ∧
      ∃ cash coll bytes,
        selectSource e.decode w.authz a id (e.initiationHash t) t.counterparty t.cashDef = some cash ∧
        selectSource e.decode w.authz a id (e.maturityHash t) (holder t) t.collateralDef = some coll ∧
        e.encodeOpening id (e.initiationHash t) (e.maturityHash t) = some bytes ∧
        p = ⟨⟨cash,{cash with account := t.initiator},t.principal⟩,
          ⟨{coll with account := t.initiator},coll,t.collateral⟩,
          ⟨t,cash,coll,now,now,none⟩,bytes⟩

theorem Opening.ok (e a t tm w p v) :
    (Opening.prepare e a t tm).run w = .ok (p,v) ↔ initiation e a t tm w p ∧ v = w := by
  isi_ok [Opening.prepare,initiation,accountsExist,accounts_ok,bne_iff_ne]
  grind

def reversal (e : Encoding) (a : AccountId) (id tm : Nat) (w : World State) (p : Plan) : Prop :=
  ∃ g, w.fam.agreements id = some g ∧ g.settled.isNone ∧ g.validLots ∧ participant g a ∧
    accountsExist g.toTerms w.ledger ∧
    ∃ now, blockTime tm = some now ∧ (now < g.maturity → g.earlyRepayment ∧ a = g.initiator) ∧
    let effective := min now g.maturity
    ∃ spec, w.ledger.spec g.cashDef = some spec ∧ ∃ pay,
      expectedCash g effective spec = some pay ∧ spec.admits pay ∧
      ∃ bytes, e.encodeClosing id effective = some bytes ∧
        p = ⟨⟨{g.cashSource with account := g.initiator},g.cashSource,pay⟩,
          ⟨g.collateralSource,{g.collateralSource with account := g.initiator},g.collateral⟩,
          {g with settled := some effective},bytes⟩

theorem Closing.ok (e a id tm w p v) :
    (Closing.prepare e a id tm).run w = .ok (p,v) ↔ reversal e a id tm w p ∧ v = w := by
  isi_ok [Closing.prepare,reversal,accountsExist,accounts_ok,checkLots_ok,ite_ok_iff]
  grind

theorem Opening.within (e a t tm) : (Opening.prepare e a t tm).Within Effects.transfers := by
  unfold Opening.prepare accounts; effects

theorem Closing.within (e a id tm) : (Closing.prepare e a id tm).Within Effects.transfers := by
  unfold Closing.prepare accounts checkLots; effects

end Iroha.Isi.Custody.Repo
