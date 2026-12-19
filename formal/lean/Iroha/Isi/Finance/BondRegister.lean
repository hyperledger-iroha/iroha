import Iroha.Isi.Finance.BondTerms

/-! # Registering a bond and recording the expired prefix of its coupon schedule -/
namespace Iroha.Isi.Finance.Bond.Register

def record (s : State) (d : AssetDefId) (t : Terms) (supply : Nat) : Record :=
  let (past, future) := t.schedule.span (·.recordDate ≤ s.now)
  {id := d, vault := s.deriveVault d, terms := t, outstanding := supply,
   flows := past.map (fun f => {terms := f, status := .recorded, recordedAt := some s.now}) ++
            future.map (fun f => {terms := f})}

def after (s : State) (d : AssetDefId) (t : Terms) (supply : Nat) :=
  let r := record s d t supply
  {(s.store r) with vaults := fun a => if a = r.vault then some d else s.vaults a}

def exec (a : AccountId) (d : AssetDefId) (t : Terms) : Prog State Unit := do
  let w ← view
  require (a == t.issuer) .unauthorized
  require t.valid .malformed
  require (w.fam.load d).isNone .alreadyExists
  require (t.payment != d) .policy
  require (w.fam.load t.payment).isNone .policy
  require (!w.fam.bonds.any (·.terms.payment == d)) .policy
  let spec ← expect (w.ledger.spec d) .notFound
  require (w.fam.globalPolicy d) .policy
  require (w.fam.owner d == t.issuer) .unauthorized
  require (spec.scale == some 0) .spec
  require (w.ledger.spec t.payment).isSome .notFound
  require (w.fam.globalPolicy t.payment) .policy
  require (w.ledger.account t.issuer) .notFound
  require (w.ledger.account t.agent) .notFound
  require (w.ledger.supply d != 0) .policy
  require (w.ledger.amount (key d t.issuer) == w.ledger.supply d) .policy
  require (t.schedule.length < 2^16) .arithmetic
  require (w.fam.now < (t.schedule.getLast?.map FlowTerms.recordDate).getD 0) .policy
  setFam (after w.fam d t (w.ledger.supply d))

theorem characterization (a d t w w') : (exec a d t).run w = .ok ((),w') ↔
    a = t.issuer ∧ t.valid ∧ (w.fam.load d).isNone ∧ (t.payment != d) = true ∧
    (w.fam.load t.payment).isNone ∧ (w.fam.bonds.any (·.terms.payment == d)) = false ∧
    ∃ spec, w.ledger.spec d = some spec ∧ w.fam.globalPolicy d ∧ w.fam.owner d = t.issuer ∧
    spec.scale = some 0 ∧ (w.ledger.spec t.payment).isSome ∧ w.fam.globalPolicy t.payment ∧
    w.ledger.account t.issuer ∧ w.ledger.account t.agent ∧ (w.ledger.supply d != 0) = true ∧
    w.ledger.amount (key d t.issuer) = w.ledger.supply d ∧ t.schedule.length < 2^16 ∧
    w.fam.now < (t.schedule.getLast?.map FlowTerms.recordDate).getD 0 ∧
    w' = {w with fam := after w.fam d t (w.ledger.supply d)} := by
  isi_ok [exec]

theorem within (a d t) : (exec a d t).Within Effects.tables := by unfold exec; effects

theorem authority (a d t w w') (h : (exec a d t).run w = .ok ((),w')) :
    a = t.issuer ∧ w.fam.owner d = a := by
  obtain ⟨ha, _, _, _, _, _, _, _, _, ho, _⟩ := (characterization ..).1 h
  exact ⟨ha, ho.trans ha.symm⟩

isi "iroha.bond" / "Register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for RegisterBond",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_global_definition(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn global_balance(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store(",
    "crates/iroha_data_model/src/bond.rs::impl BondTerms {",
    "crates/iroha_data_model/src/bond.rs::impl BondIdentifiers {",
    "crates/iroha_data_model/src/bond.rs::fn validate_label(",
    "crates/iroha_data_model/src/bond.rs::pub fn regular_coupon_payment_dates(",
    "crates/iroha_data_model/src/bond.rs::fn months_before(",
    "crates/iroha_data_model/src/bond.rs::fn civil_from_days(",
    "crates/iroha_data_model/src/bond.rs::fn days_from_civil(",
    "crates/iroha_data_model/src/bond.rs::fn days_in_month(",
    "crates/iroha_data_model/src/bond.rs::pub fn regular_coupon_amount(",
    "crates/iroha_data_model/src/bond.rs::pub fn redemption_amount(",
    "crates/iroha_data_model/src/bond.rs::pub fn registered(",
    "crates/iroha_data_model/src/bond.rs::pub fn bond_vault_account_id("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]

end Iroha.Isi.Finance.Bond.Register
