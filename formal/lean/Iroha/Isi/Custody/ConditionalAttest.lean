import Iroha.Isi.Custody.EscrowPayout

/-! A still-pending oracle may attest strictly before expiry. The final oracle sets
the ledger-time window and pays the beneficiary in the same successful overlay. -/
namespace Iroha.Isi.Custody.Escrow

def evidenceAdmitted (r : Row) (now : Nat) (e : Evidence) : Option OracleAt := do
  guard (r.kind == .conditional && !r.conditions.isEmpty)
  guard (r.status == .locked)
  let expiry ← r.expires
  guard (now < expiry)
  guard e.value.valid
  findOracle r e.id

def attested (r : Row) (now : Nat) (e : Evidence) (a : AccountId) (oracle : OracleAt) : Option Row := do
  guard (oracle.who == a)
  guard (oracle.state.attestation.isNone && oracle.state.satisfied.isNone)
  let sequence ← (r.conditions.filterMap pendingSeq).min?
  guard (oracle.seqNo == sequence)
  guard (oracle.pred.matchesValue e.value)
  return evidenceAfter r oracle a now e

def attestPlan (r : Row) (now : Nat) : Option (Row × Legs) := do
  if allSatisfied r then
    let b ← r.buyer
    return (closed r .released now,[(b,r.remaining)])
  return (r,[])

def attest (id : Id) (e : Evidence) (a : AccountId) : Prog State Unit := do
  let w ← view
  generic w.fam id
  let r ← expect (w.fam.tables.rows id) .policy
  let o ← expect (evidenceAdmitted r w.fam.context.now e) .policy
  let n ← expect (attested r w.fam.context.now e a o) .policy
  let out ← expect (attestPlan n w.fam.context.now) .policy
  finish w.fam r out.1 out.2

theorem attest_ok {id e a} {w w' : World State} :
    (attest id e a).run w = .ok ((),w') ↔ w.fam.controls id = none ∧
      ∃ r, w.fam.tables.rows id = some r ∧ ∃ o, evidenceAdmitted r w.fam.context.now e = some o ∧
        ∃ n, attested r w.fam.context.now e a o = some n ∧ ∃ out, attestPlan n w.fam.context.now = some out ∧
          Finished w w' r out.1 out.2 := by
  isi_ok [attest,generic_ok,finish_ok]

theorem attest_within (id e a) : (attest id e a).Within Effects.transfers := by
  unfold attest; effects [generic_within,finish_within]

theorem attest_authority {id e a} {w w' : World State} (h : (attest id e a).run w = .ok ((),w')) :
    ∃ r o, w.fam.tables.rows id = some r ∧ evidenceAdmitted r w.fam.context.now e = some o ∧ o.who = a := by
  obtain ⟨_,r,hr,o,ho,n,hn,_⟩ := attest_ok.mp h
  refine ⟨r,o,hr,ho,?_⟩
  by_cases eq : o.who = a
  · exact eq
  · simp [attested,eq,guard,failure] at hn

theorem attest_conservation {id e a} {w w' : World State} (h : (attest id e a).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply :=
  (attest_within _ _ _).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.Escrow
