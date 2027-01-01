import Iroha.Isi.Custody.EscrowNativeLifecycle

/-! Registered native escrow programs use the typed movement, UID, maintenance and transcript
state. Their exact characterizations concern representable Core movements. The shared numeric
adapter checks that prepared principal values still agree with the physical buckets and that a
positive maintenance collection can be realized by a movement to a distinct treasury bucket
of the same definition using the cached source balance. Unrestricted Rust absolute-write
behavior is outside these models. Cryptographic hashes and canonical encoding are inputs.
Transaction-local speculative witnesses and emitted escrow/asset events are omitted. -/
namespace Iroha.Isi.Custody.EscrowNative
open Escrow

def ClosedBy (x : Exit) (id : Escrow.Id) (a : AccountId) (w v : W) : Prop :=
  (localView w).fam.controls id = none ∧ x.prePermission w.authz a = true ∧
    ∃ r, (localView w).fam.tables.rows id = some r ∧
    ∃ out, x.plan (localView w).fam.context.now a r = some out ∧
    ∃ mid, PaidAll r out.2 (NativeWorld.synced w) mid ∧ Published out.1 none mid v

def releaseMarket (id : Escrow.Id) (a : AccountId) : Prog NativeWorld.State Unit := exitExec .release id a

theorem releaseMarket_ok {id a w v} : (releaseMarket id a).run w = .ok ((),v) ↔ ClosedBy .release id a w v := exit_ok

theorem releaseMarket_within (id a) : (releaseMarket id a).Within Effects.transfers := exit_within _ _ _

theorem releaseMarket_auth {id a w v} (h : (releaseMarket id a).run w = .ok ((),v)) :
    ∃ r, (localView w).fam.tables.rows id = some r ∧ r.seller = a := release_authority h

theorem releaseMarket_supply {id a w v} (h : (releaseMarket id a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := exit_conservation h

theorem releaseMarket_payout {id a w v} (h : (releaseMarket id a).run w = .ok ((),v)) (hi : coherent (rows w)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := exit_payout hi h

theorem releaseMarket_invariant {id a w v} (h : (releaseMarket id a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.exit .release id a) h) hi

isi "iroha.instruction.v1::escrow::ReleaseAssetEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for ReleaseAssetEscrow {",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn guard_existing(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn transfer_numeric_asset_for_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_capture(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_current(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := releaseMarket
  characterization := [releaseMarket_ok]
  effects := [releaseMarket_within]
  authority := [releaseMarket_auth]
  conservation := [releaseMarket_supply, releaseMarket_payout]
  invariant := [releaseMarket_invariant]

def cancelMarket (id : Escrow.Id) (a : AccountId) : Prog NativeWorld.State Unit := exitExec .cancel id a

theorem cancelMarket_ok {id a w v} : (cancelMarket id a).run w = .ok ((),v) ↔ ClosedBy .cancel id a w v := exit_ok

theorem cancelMarket_within (id a) : (cancelMarket id a).Within Effects.transfers := exit_within _ _ _

theorem cancelMarket_auth {id a w v} (h : (cancelMarket id a).run w = .ok ((),v)) :
    ∃ r, (localView w).fam.tables.rows id = some r ∧ r.seller = a := cancel_authority h

theorem cancelMarket_supply {id a w v} (h : (cancelMarket id a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := exit_conservation h

theorem cancelMarket_payout {id a w v} (h : (cancelMarket id a).run w = .ok ((),v)) (hi : coherent (rows w)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := exit_payout hi h

theorem cancelMarket_invariant {id a w v} (h : (cancelMarket id a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.exit .cancel id a) h) hi

isi "iroha.instruction.v1::escrow::CancelAssetEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for CancelAssetEscrow {",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn guard_existing(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn transfer_numeric_asset_for_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_capture(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_current(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := cancelMarket
  characterization := [cancelMarket_ok]
  effects := [cancelMarket_within]
  authority := [cancelMarket_auth]
  conservation := [cancelMarket_supply, cancelMarket_payout]
  invariant := [cancelMarket_invariant]

def resolveMarket (qb qs : Nat) (ev : List Nat) (id : Escrow.Id) (a : AccountId) : Prog NativeWorld.State Unit := exitExec (.resolve qb qs ev) id a

theorem resolveMarket_ok {qb qs ev id a w v} : (resolveMarket qb qs ev id a).run w = .ok ((),v) ↔ ClosedBy (.resolve qb qs ev) id a w v := exit_ok

theorem resolveMarket_within (qb qs ev id a) : (resolveMarket qb qs ev id a).Within Effects.transfers := exit_within _ _ _

theorem resolveMarket_auth {qb qs ev id a w v} (h : (resolveMarket qb qs ev id a).run w = .ok ((),v)) :
    holdsNamed w.authz a "CanResolveEscrowDispute" = true := resolve_authority h

theorem resolveMarket_supply {qb qs ev id a w v} (h : (resolveMarket qb qs ev id a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := exit_conservation h

theorem resolveMarket_payout {qb qs ev id a w v} (h : (resolveMarket qb qs ev id a).run w = .ok ((),v)) (hi : coherent (rows w)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := exit_payout hi h

theorem resolveMarket_invariant {qb qs ev id a w v} (h : (resolveMarket qb qs ev id a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.exit (.resolve qb qs ev) id a) h) hi

isi "iroha.instruction.v1::escrow::ResolveEscrowDispute" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for ResolveEscrowDispute {",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn guard_existing(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn ensure_resolution_split(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn has_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn transfer_numeric_asset_for_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_capture(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_current(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := resolveMarket
  characterization := [resolveMarket_ok]
  effects := [resolveMarket_within]
  authority := [resolveMarket_auth]
  conservation := [resolveMarket_supply, resolveMarket_payout]
  invariant := [resolveMarket_invariant]

def expireConditional (id : Escrow.Id) (a : AccountId) : Prog NativeWorld.State Unit := exitExec .expire id a

theorem expireConditional_ok {id a w v} : (expireConditional id a).run w = .ok ((),v) ↔ ClosedBy .expire id a w v := exit_ok

theorem expireConditional_within (id a) : (expireConditional id a).Within Effects.transfers := exit_within _ _ _

theorem expireConditional_permissionless (a : AccountId) {id old w v} (h : (expireConditional id old).run w = .ok ((),v)) :
    (expireConditional id a).run w = .ok ((),v) := expire_permissionless a h

theorem expireConditional_supply {id a w v} (h : (expireConditional id a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := exit_conservation h

theorem expireConditional_payout {id a w v} (h : (expireConditional id a).run w = .ok ((),v)) (hi : coherent (rows w)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := exit_payout hi h

theorem expireConditional_invariant {id a w v} (h : (expireConditional id a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.exit .expire id a) h) hi

isi "iroha.instruction.v1::escrow::ExpireConditionalEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for ExpireConditionalEscrow {",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn guard_existing(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn ensure_conditional_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn transfer_numeric_asset_for_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_capture(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_current(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := expireConditional
  characterization := [expireConditional_ok]
  effects := [expireConditional_within]
  authority := [expireConditional_permissionless]
  conservation := [expireConditional_supply, expireConditional_payout]
  invariant := [expireConditional_invariant]

theorem attestation_invariant {id e a w v} (h : (attest id e a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.attest id e a) h) hi

isi "iroha.instruction.v1::escrow::AttestEscrowCondition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for AttestEscrowCondition {",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn guard_existing(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn ensure_conditional_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn validate_conditional_escrow_value(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn conditional_escrow_predicate_matches(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn transfer_numeric_asset_for_escrow(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_native_escrow_movement(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_capture(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_current(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn observe_balance(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := attest
  characterization := [attest_ok]
  effects := [attest_within]
  authority := [attest_authority]
  conservation := [attest_conservation, attest_payout]
  invariant := [attestation_invariant]

end Iroha.Isi.Custody.EscrowNative
