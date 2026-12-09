import Iroha.Isi.Finance.BondState

/-! # Paying-agent replacement, payment default, closing and issuer calls -/
namespace Iroha.Isi.Finance.Bond

namespace ReplacePayingAgent

def after (r : Record) (agent : AccountId) : Record := {r with terms := {r.terms with agent}}

def exec (a : AccountId) (d : AssetDefId) (agent : AccountId) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.load d) .notFound
  require (a == r.terms.issuer) .unauthorized
  require (agent != r.terms.agent) .policy
  expectNone (w.fam.vaults agent) .policy
  require (w.ledger.account agent) .notFound
  setFam (w.fam.store (after r agent))

theorem characterization (a d agent w w') : (exec a d agent).run w = .ok ((),w') ↔
    ∃ r, w.fam.load d = some r ∧ a = r.terms.issuer ∧ (agent != r.terms.agent) = true ∧
      w.fam.vaults agent = none ∧ w.ledger.account agent ∧
      w' = {w with fam := w.fam.store (after r agent)} := by isi_ok [exec]

theorem authority (a d agent w w') (h : (exec a d agent).run w = .ok ((),w')) :
    ∃ r, w.fam.load d = some r ∧ a = r.terms.issuer := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 h; exact ⟨r,hr,ha⟩

theorem within (a d agent) : (exec a d agent).Within Effects.tables := by unfold exec; effects

isi "iroha.bond" / "ReplacePayingAgent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for ReplaceBondPayingAgent",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn load(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
end ReplacePayingAgent

namespace DeclareDefault

def after (r : Record) (i digest : Nat) (f : Flow) : Record :=
  {r.setFlow i {f with status := .defaulted, evidence := some digest} with life := .defaulted}

def canMiss (f : Flow) :=
  f.status == .scheduled || (f.status == .recorded && f.due != 0)

def exec (a : AccountId) (d : AssetDefId) (i digest : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.load d) .notFound
  require (a == r.terms.agent) .unauthorized
  require r.servicing .policy
  let f ← expect r.flows[i]? .notFound
  require (canMiss f) .policy
  require (min maxU64 (f.terms.paymentDate + r.terms.grace) < w.fam.now) .policy
  setFam (w.fam.store (after r i digest f))

theorem characterization (a d i digest w w') : (exec a d i digest).run w = .ok ((),w') ↔
    ∃ r, w.fam.load d = some r ∧ a = r.terms.agent ∧ r.servicing ∧
    ∃ f, r.flows[i]? = some f ∧ canMiss f ∧
      min maxU64 (f.terms.paymentDate + r.terms.grace) < w.fam.now ∧
      w' = {w with fam := w.fam.store (after r i digest f)} := by isi_ok [exec]

theorem authority (a d i digest w w') (h : (exec a d i digest).run w = .ok ((),w')) :
    ∃ r, w.fam.load d = some r ∧ a = r.terms.agent := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 h; exact ⟨r,hr,ha⟩

theorem within (a d i digest) : (exec a d i digest).Within Effects.tables := by unfold exec; effects

isi "iroha.bond" / "DeclareDefault" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for DeclareBondDefault",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_paying_agent(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_servicing(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::const fn is_servicing(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn cashflow_mut(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn load(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
end DeclareDefault

namespace CloseCashflow

def after (r : Record) (i now : Nat) (f : Flow) : Record :=
  (r.setFlow i {f with status := .closed, closedAt := some now}).mature

def exec (a : AccountId) (d : AssetDefId) (i : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.load d) .notFound
  require (a == r.terms.agent) .unauthorized
  let f ← expect r.flows[i]? .notFound
  require (f.status == .funded) .policy
  require (f.terms.paymentDate ≤ w.fam.now) .policy
  let _ ← expect (checkedSub f.funded f.paid) .arithmetic
  setFam (w.fam.store (after r i w.fam.now f))

theorem characterization (a d i w w') : (exec a d i).run w = .ok ((),w') ↔
    ∃ r, w.fam.load d = some r ∧ a = r.terms.agent ∧
    ∃ f, r.flows[i]? = some f ∧ f.status = .funded ∧ f.terms.paymentDate ≤ w.fam.now ∧
      (∃ q, checkedSub f.funded f.paid = some q) ∧
      w' = {w with fam := w.fam.store (after r i w.fam.now f)} := by isi_ok [exec]

theorem authority (a d i w w') (h : (exec a d i).run w = .ok ((),w')) :
    ∃ r, w.fam.load d = some r ∧ a = r.terms.agent := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 h; exact ⟨r,hr,ha⟩

/-- Closing leaves all unclaimed entitlement rows and vault balances available. -/
theorem preserves_entitlements (a d i w w') (h : (exec a d i).run w = .ok ((),w')) :
    w'.fam.entitlements = w.fam.entitlements ∧ w'.ledger = w.ledger := by
  obtain ⟨_,_,_,_,_,_,_,_,rfl⟩ := (characterization ..).1 h; exact ⟨rfl,rfl⟩

theorem within (a d i) : (exec a d i).Within Effects.tables := by unfold exec; effects

isi "iroha.bond" / "CloseCashflow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for CloseBondCashflow",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_paying_agent(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn mature_if_complete(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn cashflow(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn load(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  invariant := [preserves_entitlements]
end CloseCashflow

namespace Call

def couponAt (date : Nat) (f : Flow) : Bool := f.terms.kind == .coupon && f.terms.paymentDate == date

def cancellable (f : Flow) (flows : List Flow) :=
  flows.all fun later => later.terms.index ≤ f.terms.index || later.status == .scheduled

def after (r : Record) (f : Flow) (date rate : Nat) : Record :=
  let updated := r.flows.map fun later =>
    if later.terms.index > f.terms.index then {later with status := .cancelled} else later
  {r with life := .called, flows := updated ++
    [{terms := ⟨r.flows.length,.redemption,f.terms.recordDate,date,rate⟩}]}

def exec (a : AccountId) (d : AssetDefId) (date : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.load d) .notFound
  require (a == r.terms.issuer) .unauthorized
  require (r.life == .active) .policy
  let c ← expect r.terms.call .policy
  require (c.firstDate ≤ date) .policy
  require (min maxU64 (w.fam.now + c.notice) ≤ date) .policy
  require (date < r.terms.maturity) .policy
  let f ← expect (r.flows.find? (couponAt date)) .policy
  require (f.status == .scheduled) .policy
  let rate ← expect (decimalRatio r.terms.denomination c.priceBps 10000) .arithmetic
  require (cancellable f r.flows) .policy
  require (r.flows.length < 2^16) .arithmetic
  setFam (w.fam.store (after r f date rate))

theorem characterization (a d date w w') : (exec a d date).run w = .ok ((),w') ↔
    ∃ r, w.fam.load d = some r ∧ a = r.terms.issuer ∧ r.life = .active ∧
    ∃ c, r.terms.call = some c ∧ c.firstDate ≤ date ∧ min maxU64 (w.fam.now+c.notice) ≤ date ∧
    date < r.terms.maturity ∧ ∃ f, r.flows.find? (couponAt date) = some f ∧ f.status = .scheduled ∧
    ∃ rate, decimalRatio r.terms.denomination c.priceBps 10000 = some rate ∧
    cancellable f r.flows ∧ r.flows.length < 2^16 ∧
    w' = {w with fam := w.fam.store (after r f date rate)} := by isi_ok [exec]

theorem authority (a d date w w') (h : (exec a d date).run w = .ok ((),w')) :
    ∃ r, w.fam.load d = some r ∧ a = r.terms.issuer := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 h; exact ⟨r,hr,ha⟩

theorem within (a d date) : (exec a d date).Within Effects.tables := by unfold exec; effects

isi "iroha.bond" / "Call" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for CallBond",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn load(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store(",
    "crates/iroha_data_model/src/bond.rs::pub fn redemption_amount(",
    "crates/iroha_data_model/src/bond.rs::pub fn scheduled("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
end Call
end Iroha.Isi.Finance.Bond
