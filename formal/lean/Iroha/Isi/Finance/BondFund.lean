import Iroha.Isi.Finance.BondMovement

/-! # Funding a recorded cash flow from the signer's global payment balance -/
namespace Iroha.Isi.Finance.Bond
open Iroha.Isi.Asset

def controller (w : Numeric.W) (a : AccountId) : Except Err Unit := do
  let allowed ← w.fam.admission.allowedAlgorithms
  for entry in w.fam.admission.controllerKeys a do
    let algorithm ← lookup entry .malformed
    check (allowed.contains algorithm)

def ensureVault (a : AccountId) : Prog Numeric.State Unit := do
  let w ← view
  let _ ← readResult (controller w a)
  if !w.ledger.account a then ledger (.account a true)

def accountAfter (w : Numeric.W) (a : AccountId) :=
  if w.ledger.account a then w else
    {w with ledger := {w.ledger with account := fun x => if x = a then true else w.ledger.account x}}

theorem ensureVault_ok (a : AccountId) (w w' : Numeric.W) {u : Unit} :
    (ensureVault a).run w = .ok (u,w') ↔ controller w a = .ok () ∧ w' = accountAfter w a := by
  cases u
  cases ha : w.ledger.account a <;>
    simp only [ensureVault,accountAfter,bind_ok_iff,view_ok_iff,readResult_ok,
      exists_and_left,exists_and_right,exists_eq_left,and_assoc]
    <;> simp [ha,LedgerEvent.apply] <;> grind
/-- The same physical asset index serves the next recording page. -/
def finishBook (start : Full) (n : Numeric.State) (book : State) : Full :=
  {start with numeric := n, book := reindex start.numeric.maintenance.indices.keys n.maintenance.indices.keys book}

namespace FundCashflow

def fundClass : Effects := {fam := true, moves := true, registers := true}

def legs (s : Full) (a : AccountId) (d : AssetDefId) (i : Nat) (src : AssetKey) (r : Record)
    (f : Flow) : Prog Numeric.State Unit := do
  if f.due != 0 then
    ensureVault r.vault
    movement s.book s .funding a d i src (key r.terms.payment r.vault) f.due f.funded f.paid

def LegResult (s : Full) (a : AccountId) (d : AssetDefId) (i : Nat) (src : AssetKey) (r : Record) (f : Flow) (w v : Numeric.W) : Prop :=
  if f.due = 0 then v = w else
    controller w r.vault = .ok () ∧ MovementResult s.book s .funding a d i src
      (key r.terms.payment r.vault) f.due f.funded f.paid (accountAfter w r.vault) v

theorem legs_ok (s a d i src r f w v) {u : Unit} :
    (legs s a d i src r f).run w = .ok (u,v) ↔ LegResult s a d i src r f w v := by
  cases u
  by_cases zero : f.due = 0
  · simp [legs,LegResult,zero,eq_comm]
  · simp only [legs,LegResult,if_false,bne_iff_ne,ne_eq,zero,not_false_eq_true,if_true]
    isi_ok [ensureVault_ok,movement_ok]

def after (b : State) (r : Record) (i : Nat) (f : Flow) :=
  b.store (r.setFlow i {f with status := .funded, funded := f.due, fundedAt := some b.now})

def exec (a : AccountId) (d : AssetDefId) (i : Nat) (src : AssetKey) : Prog Full Unit := do
  let w ← view
  let b := w.fam.book
  let r ← expect (b.load d) .notFound
  require (a == r.terms.agent || a == r.terms.issuer) .unauthorized
  require r.servicing .policy
  require (src == key r.terms.payment a) .unauthorized
  let f ← expect r.flows[i]? .notFound
  require (f.status == .recorded) .policy
  (legs w.fam a d i src r f).lift numericLens
  modifyFam fun m => finishBook w.fam m.numeric (after b r i f)

theorem characterization (a d i src w w') : (exec a d i src).run w = .ok ((),w') ↔
    ∃ r, w.fam.book.load d = some r ∧ (a = r.terms.agent ∨ a = r.terms.issuer) ∧
    r.servicing ∧ src = key r.terms.payment a ∧ ∃ f, r.flows[i]? = some f ∧ f.status = .recorded ∧
    ∃ v, LegResult w.fam a d i src r f (numericWorld w) v ∧
      w' = ⟨v.ledger,v.authz,finishBook w.fam v.fam (after w.fam.book r i f)⟩ := by
  isi_ok [exec,numeric_lift_ok,legs_ok,liftResult]
  grind

theorem authority (a d i src w w') (h : (exec a d i src).run w = .ok ((),w')) :
    ∃ r, w.fam.book.load d = some r ∧ (a = r.terms.agent ∨ a = r.terms.issuer) ∧
      src = key r.terms.payment a := by
  obtain ⟨r,hr,ha,_,hs,_⟩ := (characterization ..).1 h; exact ⟨r,hr,ha,hs⟩

theorem vaults_eq (a d i src w w') (h : (exec a d i src).run w = .ok ((),w')) :
    w'.fam.book.vaults = w.fam.book.vaults := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,rfl⟩ := (characterization ..).1 h; rfl

theorem within (a d i src) : (exec a d i src).Within fundClass := by
  have hleg (s a' d' i' src' r f) : (legs s a' d' i' src' r f).Within fundClass := by
    have hmove (s b p a d i x y q u v) : (movement s b p a d i x y q u v).Within fundClass := by
      apply (movement_within ..).mono (by simp [fundClass]) (by simp [Effects.transfers])
      intro e h; cases e <;> simp_all [Effects.transfers,fundClass,Effects.allows]
    unfold legs ensureVault
    effects [readResult_within,hmove]
  unfold exec
  effects [Prog.Within.lift numericLens,hleg]

theorem conservation (a d i src w w') (h : (exec a d i src).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

isi "iroha.bond" / "FundCashflow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/bond.rs::impl Execute for FundBondCashflow",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_servicing(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn cashflow(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn store(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_bond_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_resolved_numeric_asset_transfer_policies(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_transfer_delta_exact_with_control_policy(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::pub(crate) fn apply_with_prepared_transfer_transcripts<T>("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  conservation := [conservation]

end FundCashflow
end Iroha.Isi.Finance.Bond
