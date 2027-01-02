import Iroha.Isi.SorafsMarket.Reserve.Reachable

/-! # SoraFS reserve: catalog entries -/

namespace Iroha.Isi.SorafsMarket.Reserve

isi "iroha.instruction.v1::sorafs::SetSorafsReservePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for SetSorafsReservePolicy",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn backs_privacy_pool(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn ensure_apr_rotation_has_no_debt(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn append_reserve_event_journal(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn emit_reserve_policy_activation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn validate_event_journal_head(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn validate_event_successor(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn validate_persisted_event(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn ensure_no_event_after_head(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn ensure_reserve_namespace_empty(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn require_governance(",
    "crates/iroha_data_model/src/sorafs/reserve.rs::impl ReserveAuthorityPolicyV1 {",
    "crates/iroha_data_model/src/sorafs/reserve/history.rs::pub fn validate_policy_record("]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision, SetPolicy.unpooled, Inv.set]

isi "iroha.instruction.v1::sorafs::RegisterSorafsReserveAccount" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for RegisterSorafsReserveAccount",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn active_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn require_operations_authority(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn registered_provider_owner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn credit_cap(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn emit_reserve_event(",
    "crates/iroha_data_model/src/sorafs/reserve/history.rs::pub fn validate_provider_record("]
  model := Register.exec
  characterization := [Register.ok_iff]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.once, Inv.register]

isi "iroha.instruction.v1::sorafs::RequestSorafsReserveMovement" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for RequestSorafsReserveMovement",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn provider_for_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn advance_provider_revision(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn validate_movement_record("]
  model := Request.exec
  characterization := [Request.ok_iff]
  effects := [Request.within]
  authority := [Request.authority]
  invariant := [Request.once, Inv.request]

isi "iroha.instruction.v1::sorafs::DecideSorafsReserveMovement" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for DecideSorafsReserveMovement",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn credit_after_verified_reserve_withdrawal(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::pub(super) fn validate_verified_reserve_withdrawal(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn require_decision_authority(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn accrue_interest(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn transfer(",
    "crates/iroha_data_model/src/sorafs/reserve.rs::impl ReserveProviderAccountV1 {",
    "crates/iroha_data_model/src/sorafs/reserve.rs::impl ReservePolicyV1 {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_sorafs_reserve_withdrawal("]
  model := Decide.exec
  characterization := [Decide.ok_iff]
  effects := [Decide.within]
  authority := [Decide.authority]
  conservation := [Decide.conserves]
  invariant := [Decide.once, Inv.decide]

isi "iroha.instruction.v1::sorafs::ChargeSorafsReserveRent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for ChargeSorafsReserveRent",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn ensure_provider_timestamp(",
    "crates/iroha_data_model/src/sorafs/reserve.rs::impl ReserveQuote {",
    "crates/iroha_data_model/src/sorafs/reserve.rs::fn prorated_interest("]
  model := Charge.exec
  characterization := [Charge.ok_iff]
  effects := [Charge.within]
  authority := [Charge.authority]
  conservation := [Charge.conserves]
  invariant := [Inv.charge]

isi "iroha.instruction.v1::sorafs::AdvanceSorafsReserveLifecycle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for AdvanceSorafsReserveLifecycle",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn provider_spendable_balance("]
  model := Advance.exec
  characterization := [Advance.ok_iff]
  effects := [Advance.within]
  authority := [Advance.authority]
  invariant := [Inv.advance]

isi "iroha.instruction.v1::sorafs::DrawSorafsReserveCredit" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for DrawSorafsReserveCredit"]
  model := Draw.exec
  characterization := [Draw.ok_iff]
  effects := [Draw.within]
  authority := [Draw.authority]
  conservation := [Draw.conserves]
  invariant := [Inv.draw]

isi "iroha.instruction.v1::sorafs::RepaySorafsReserveCredit" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for RepaySorafsReserveCredit"]
  model := Repay.exec
  characterization := [Repay.ok_iff]
  effects := [Repay.within]
  authority := [Repay.authority]
  conservation := [Repay.conserves]
  invariant := [Inv.repay]

isi "iroha.instruction.v1::sorafs::SubmitSorafsReserveAppeal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for SubmitSorafsReserveAppeal",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn validate_appeal_record("]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.authority]
  invariant := [Submit.once, Inv.submit]

isi "iroha.instruction.v1::sorafs::DecideSorafsReserveAppeal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::impl Execute for DecideSorafsReserveAppeal"]
  model := Judge.exec
  characterization := [Judge.ok_iff]
  effects := [Judge.within]
  authority := [Judge.authority]
  invariant := [Judge.once, Inv.judge]

end Iroha.Isi.SorafsMarket.Reserve
