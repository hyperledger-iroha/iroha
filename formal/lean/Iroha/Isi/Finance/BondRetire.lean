import Iroha.Isi.Finance.BondFund
import Iroha.Isi.Finance.BondBurn

/-! # Treasury retirement, including the issuer's outstanding collateral obligations -/
namespace Iroha.Isi.Finance.Bond.RetireTreasuryUnits
open Iroha.Isi.Asset

def reserved (s : State) (d : AssetDefId) (a : AccountId) : Except Err Nat := do
  let ids := ((s.repoByCounterparty a ++ s.repoByCustodian a).eraseDups).mergeSort
  ids.foldlM (init := 0) fun total id => do
    let some agr := s.agreements id | return total
    if agr.active && agr.custody == key d a then need (checkedAdd total agr.quantity)
    else pure total

def after (r : Record) (outstanding retired : Nat) : Record :=
  let updated := {r with outstanding, retired}
  if outstanding == 0 && updated.servicing then
    let fs := r.flows.map fun f => if f.status == .scheduled then {f with status := .cancelled} else f
    {updated with flows := fs}.mature
  else updated

def exec (a : AccountId) (d : AssetDefId) (q : Nat) : Prog Full Unit := do
  let w ← view
  let b := w.fam.book
  let r ← expect (b.load d) .notFound
  require (a == r.terms.issuer) .unauthorized
  require (q != 0 && q % 10^maxScale == 0) .policy
  require (!r.flows.any (·.status == .recording)) .policy
  let held := w.ledger.amount (key d a)
  let locked ← fromResult (reserved b d a)
  require (q ≤ (checkedSub held locked).getD 0) .policy
  (verifiedBurn b .treasury a (key d a) q).lift numericLens
  let outstanding ← expect (checkedSub r.outstanding q) .arithmetic
  let retired ← expect (checkedAdd r.retired q) .arithmetic
  modifyFam fun m => finishBook w.fam m.numeric (b.store (after r outstanding retired))

theorem characterization (a d q w w') : (exec a d q).run w = .ok ((),w') ↔
    ∃ r, w.fam.book.load d = some r ∧ a = r.terms.issuer ∧ (q != 0) = true ∧
    q % 10^maxScale = 0 ∧ (r.flows.any (·.status == .recording)) = false ∧
    ∃ locked, reserved w.fam.book d a = .ok locked ∧
    q ≤ (checkedSub (w.ledger.amount (key d a)) locked).getD 0 ∧
    ∃ v, BurnResult w.fam.book .treasury a (key d a) q (numericWorld w) v ∧
    ∃ outstanding, checkedSub r.outstanding q = some outstanding ∧
    ∃ retired, checkedAdd r.retired q = some retired ∧
    w' = ⟨v.ledger,v.authz,finishBook w.fam v.fam (w.fam.book.store (after r outstanding retired))⟩ := by
  isi_ok [exec,numeric_lift_ok,verifiedBurn_ok,fromResult_ok,liftResult]
  grind

theorem within (a d q) : (exec a d q).Within burnClass := by
  unfold exec; effects [fromResult_within,Prog.Within.lift numericLens,verifiedBurn_within]

theorem authority (a d q w w') (ok : (exec a d q).run w = .ok ((),w')) :
    ∃ r, w.fam.book.load d = some r ∧ a = r.terms.issuer := by
  obtain ⟨r,hr,ha,_⟩ := (characterization ..).1 ok; exact ⟨r,hr,ha⟩

theorem vaults_eq (a d q w w') (h : (exec a d q).run w = .ok ((),w')) :
    w'.fam.book.vaults = w.fam.book.vaults := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,rfl⟩ := (characterization ..).1 h; rfl

theorem conservation (a d q w w') (ok : (exec a d q).run w = .ok ((),w')) (asset : AssetDefId) :
    w'.ledger.supply asset + burnedBy asset ((exec a d q).trace w) = w.ledger.supply asset :=
  supply_burns (within ..) ok _

theorem retired_supply (a d q w w') (ok : (exec a d q).run w = .ok ((),w')) :
    w'.ledger.supply d + q = w.ledger.supply d ∧
    ∀ asset, asset ≠ d → w'.ledger.supply asset = w.ledger.supply asset := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,hb,_,_,_,_,rfl⟩ := (characterization ..).1 ok
  exact burn_exact hb

/-- Every successful burn leaves enough units to return the checked repo collateral. -/
theorem collateral_cover (a d q w w') (ok : (exec a d q).run w = .ok ((),w')) :
    ∃ locked, reserved w.fam.book d a = .ok locked ∧ locked + q ≤ w.ledger.amount (key d a) := by
  obtain ⟨_,_,_,hn,_,_,locked,hr,hq,_⟩ := (characterization ..).1 ok
  refine ⟨locked,hr,?_⟩
  cases he : checkedSub (w.ledger.amount (key d a)) locked with
  | none => simp [he] at hq; simp [hq] at hn
  | some v =>
    have := checkedSub_eq_some.1 he
    simp [he] at hq
    omega

isi "iroha.bond" / "RetireTreasuryUnits" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for RetireBondTreasuryUnits",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn issuer_repo_collateral(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn recording_in_progress(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn mature_if_complete(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bond_treasury_retirement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_checked_numeric_asset_burn(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_supply_quantity_candidate<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_debit(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  conservation := [conservation,retired_supply]
  invariant := [collateral_cover]

end Iroha.Isi.Finance.Bond.RetireTreasuryUnits
