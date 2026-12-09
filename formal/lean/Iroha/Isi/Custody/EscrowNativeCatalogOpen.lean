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

def openMarket (t : Terms) (a : AccountId) : Prog NativeWorld.State Unit := fresh (.market) t a

theorem openMarket_ok {t a w v} : (openMarket t a).run w = .ok ((),v) ↔ Fresh (.market) t a w v := fresh_ok

theorem openMarket_within (t a) : (openMarket t a).Within openingEffects := fresh_within _ _ _

theorem openMarket_auth {t a w v} (h : (openMarket t a).run w = .ok ((),v)) :
    w.ledger.account a = true ∧ ∃ p, prepareFresh (localView w) (.market) t a = some p ∧ p.row.seller = a :=
  fresh_authority h

theorem openMarket_supply {t a w v} (h : (openMarket t a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := fresh_conservation h

theorem openMarket_invariant {t a w v} (h : (openMarket t a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.fresh (.market) t a) h) hi

isi "iroha.instruction.v1::escrow::OpenAssetEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for OpenAssetEscrow {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_reserved_native_escrow_id(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub fn escrow_custody_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn ensure_positive(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_opening_from(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_opening(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_captured_asset_escrow_entry(",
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
  model := openMarket
  characterization := [openMarket_ok]
  effects := [openMarket_within]
  authority := [openMarket_auth]
  conservation := [openMarket_supply]
  invariant := [openMarket_invariant]

def openConditional (b : AccountId) (cs : List Condition) (expiry : Nat) (t : Terms) (a : AccountId) : Prog NativeWorld.State Unit := fresh (.conditional b cs expiry) t a

theorem openConditional_ok {b cs expiry t a w v} : (openConditional b cs expiry t a).run w = .ok ((),v) ↔ Fresh (.conditional b cs expiry) t a w v := fresh_ok

theorem openConditional_within (b cs expiry t a) : (openConditional b cs expiry t a).Within openingEffects := fresh_within _ _ _

theorem openConditional_auth {b cs expiry t a w v} (h : (openConditional b cs expiry t a).run w = .ok ((),v)) :
    w.ledger.account a = true ∧ ∃ p, prepareFresh (localView w) (.conditional b cs expiry) t a = some p ∧ p.row.seller = a :=
  fresh_authority h

theorem openConditional_supply {b cs expiry t a w v} (h : (openConditional b cs expiry t a).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := fresh_conservation h

theorem openConditional_invariant {b cs expiry t a w v} (h : (openConditional b cs expiry t a).run w = .ok ((),v))
    (hi : coherent (rows w)) : coherent (rows v) :=
  step_coherent (.run (.fresh (.conditional b cs expiry) t a) h) hi

isi "iroha.instruction.v1::escrow::OpenConditionalEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for OpenConditionalEscrow {",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn reject_reserved_native_escrow_id(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub fn escrow_custody_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn ensure_positive(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_opening_from(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_opening(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_captured_asset_escrow_entry(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn prepare_conditional_escrow_opening(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn fund_from_opener_and_record(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn record_funded(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::fn validate_conditional_escrow_value(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn opening_holding_ceiling(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn check_opening(",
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
  model := openConditional
  characterization := [openConditional_ok]
  effects := [openConditional_within]
  authority := [openConditional_auth]
  conservation := [openConditional_supply]
  invariant := [openConditional_invariant]

end Iroha.Isi.Custody.EscrowNative
