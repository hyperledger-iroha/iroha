import Iroha.Isi.Amx.Participant

/-! Projection of a validated native AMX participant into wallet and asset operations.
Quantities, including quoted fees, use the ledger's exact units. The original assessment
identity determines its billing month and the original policy determines its treasury. -/

namespace Iroha.Isi.Amx

structure Balances where
  participant : Option Participant
  restricted : AssetDefId → Bool
  billingMonth : Nat → Nat

namespace Balances

def paymentAsset (s : Balances) (a : AccountId) (d : AssetDefId) : AssetKey :=
  ⟨a, d, s.participant.elim .global fun p =>
    if s.restricted d then .dataspace ⟨p.dataspace⟩ else .global⟩

def retained (s : Balances) (a : AccountId) : Bool :=
  s.participant.any fun p => p.custody == a || p.escrows.any fun e =>
    e.settled.isNone && (e.leg.source.account == a || e.leg.destination == a)

def pendingPayment (s : Balances) (a : AccountId) (month : Nat) : Bool :=
  s.participant.any fun p => p.escrows.any fun e =>
    e.settled.isNone && e.leg.assessment.any fun q =>
      q.payer == a && s.billingMonth q.identity == month

/-- Both a principal refund and incoming principal reserve credit capacity.
Only a payer refund or a treasury credit includes the fee. A beneficiary of an
assessed payment must also stay within the minor-unit limit, even for zero fees. -/
def reservedCredit (s : Balances) (k : AssetKey) : Nat × Bool :=
  match s.participant with
  | none => (0, false)
  | some p =>
    if k.scope != .dataspace ⟨p.dataspace⟩ then (0, false) else
    p.escrows.foldl (fun (total, retail) e =>
      if e.settled.isSome || e.leg.source.definition != k.definition then (total, retail) else
      let payer := e.leg.source.account == k.account
      let payee := e.leg.destination == k.account
      let principal := if payer || payee then e.leg.amount else 0
      match e.leg.assessment with
      | none => (total + principal, retail)
      | some q =>
        let fee := payer || q.treasury == k.account
        (total + principal + (if fee then q.fee else 0), retail || fee || payee)) (0, false)

end Balances
end Iroha.Isi.Amx
