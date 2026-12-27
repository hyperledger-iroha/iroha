import Iroha.Isi.Finance.RwaTransfer

/-! Catalog entries for the two native RWA transfer operations. -/
namespace Iroha.Isi.Finance.Rwa
open Iroha.Isi.Asset

namespace Transfer

def exec (a : AccountId) (src : AccountId) (x : Split.Args) : Prog State Unit := Motion.exec (Split.Mode.ordinary src) a x

theorem ok (a src x) (w w' : W) :
    (exec a src x).run w = .ok ((),w') ↔ Motion.Success (Split.Mode.ordinary src) a x w w' :=
  Motion.ok ..

theorem effect (a src x) : (exec a src x).Within Admission.effectClass := Motion.effect (.ordinary src) a x

theorem authority (a src x) {w w' : W} (h : (exec a src x).run w = .ok ((),w')) :
    ∃ n r, Motion.AdmissionSuccess a x.dest (project assetsLens w) n ∧ w.fam.lots.rows x.id = some r ∧
      authorized n.authz a r = true ∧ r.owner = src ∧ thawed n.authz a r = true :=
  Motion.authority h

theorem conservation (a src x) {w w' : W} (h : (exec a src x).run w = .ok ((),w')) :
    Split.Accounting w.fam.lots w'.fam.lots (Split.Mode.ordinary src) x := Motion.conservation h

theorem supply (a src x) {w w' : W} (h : (exec a src x).run w = .ok ((),w')) (d : AssetDefId) :
    w'.ledger.supply d + burnedBy d ((exec a src x).trace w) = w.ledger.supply d := Motion.supply h d

theorem covered (a src x) {w w' : W} (h : (exec a src x).run w = .ok ((),w')) :
    HeldCovered w.fam.lots → HeldCovered w'.fam.lots := Motion.covered h

isi "iroha.rwa" / "Transfer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for TransferRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_available(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn child_from_parent(",
    "crates/iroha_data_model/src/rwa.rs::pub fn available_quantity(",
    "crates/iroha_core/src/state.rs::pub fn next_generated_rwa_id(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_rwa_entry(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_rwa_owner_index(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn load_account_admission_policy(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn ensure_controller_allowed_for_implicit_admission(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(crate) fn ensure_clear_curve_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn apply_implicit_creation_fee(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn create_implicit_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_account_admission_fee_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_account_admission_fee_burn("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  conservation := [conservation,supply]
  invariant := [covered]

end Transfer

namespace ForceTransfer

def exec (a : AccountId) (x : Split.Args) : Prog State Unit := Motion.exec Split.Mode.forced a x

theorem ok (a x) (w w' : W) :
    (exec a x).run w = .ok ((),w') ↔ Motion.Success Split.Mode.forced a x w w' :=
  Motion.ok ..

theorem effect (a x) : (exec a x).Within Admission.effectClass := Motion.effect .forced a x

theorem authority (a x) {w w' : W} (h : (exec a x).run w = .ok ((),w')) :
    ∃ n r, Motion.AdmissionSuccess a x.dest (project assetsLens w) n ∧ w.fam.lots.rows x.id = some r ∧
      r.controls.forceTransfer = true ∧ controller n.authz a r = true :=
  Motion.authority h

theorem conservation (a x) {w w' : W} (h : (exec a x).run w = .ok ((),w')) :
    Split.Accounting w.fam.lots w'.fam.lots Split.Mode.forced x := Motion.conservation h

theorem supply (a x) {w w' : W} (h : (exec a x).run w = .ok ((),w')) (d : AssetDefId) :
    w'.ledger.supply d + burnedBy d ((exec a x).trace w) = w.ledger.supply d := Motion.supply h d

theorem covered (a x) {w w' : W} (h : (exec a x).run w = .ok ((),w')) :
    HeldCovered w.fam.lots → HeldCovered w'.fam.lots := Motion.covered h

isi "iroha.rwa" / "ForceTransfer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for ForceTransferRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_controller_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_available(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn child_from_parent(",
    "crates/iroha_data_model/src/rwa.rs::pub fn available_quantity(",
    "crates/iroha_core/src/state.rs::pub fn next_generated_rwa_id(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_rwa_entry(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_rwa_owner_index(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn load_account_admission_policy(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn ensure_controller_allowed_for_implicit_admission(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(crate) fn ensure_clear_curve_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn apply_implicit_creation_fee(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn create_implicit_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_account_admission_fee_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_account_admission_fee_burn("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  conservation := [conservation,supply]
  invariant := [covered]

end ForceTransfer

end Iroha.Isi.Finance.Rwa
