import Iroha.Isi.Custody.VpnFullReachable

/-! VPN catalog. The composed numeric model inherits alignment of cached and prepared balances.
IP/key encodings, canonical bytes and cryptographic operations are parameters. Telemetry and
transfer events are omitted. The receipt history and membership indexes are persistent state. -/
namespace Iroha.Isi.Custody.Vpn.Full

theorem opening_accounts {c ctx a q w v} (h : (openLease c ctx a q).run w = .ok ((),v))
    (hs : WellAccounted w.fam.localTables) : WellAccounted v.fam.localTables := (open_writes h).accounted hs

theorem settlement_accounts {c ctx a lease p v w t} (h : (settle c ctx a lease p v).run w = .ok ((),t))
    (hs : WellAccounted w.fam.localTables) : WellAccounted t.fam.localTables := (settle_writes h).accounted hs

theorem refund_accounts {c ctx a lease w v} (h : (refund c ctx a lease).run w = .ok ((),v))
    (hs : WellAccounted w.fam.localTables) : WellAccounted v.fam.localTables := (refund_writes h).accounted hs

isi "iroha.instruction.v1::vpn::OpenVpnLeaseEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/vpn.rs::impl Execute for OpenVpnLeaseEscrow",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn verify_operator_quote(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn vpn_quote_operator_is_authorized<W: WorldReadOnly>(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn validate_static_vpn_quote(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn ensure_canonical_quote_policy(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn release_expired_vpn_claims_for_quote(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn refund_active_vpn_lease(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn vpn_lease_custody_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn ensure_custody_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_vpn_numeric_batch(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_authorization(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn aggregate(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn ensure_active_vpn_claims_available(",
    "crates/iroha_core/src/state.rs::fn untrack_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn untrack_settled_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_settled_vpn_lease(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_quote_projection(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_transition("]
  model := openLease
  characterization := [open_ok]
  effects := [open_within]
  authority := [open_authority]
  conservation := [open_conserves]
  invariant := [opening_accounts]

isi "iroha.instruction.v1::vpn::SettleVpnLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/vpn.rs::impl Execute for SettleVpnLease",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn verify_vpn_settlement(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn transfer_numeric_asset_for_vpn(",
    "crates/iroha_data_model/src/soranet/vpn.rs::pub fn verify_settlement_evidence(",
    "crates/iroha_data_model/src/soranet/vpn.rs::fn verify_vpn_receipt_usage(",
    "crates/iroha_data_model/src/soranet/vpn.rs::pub fn fee_for_usage(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_vpn_numeric_batch(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_authorization(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn aggregate(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn ensure_active_vpn_claims_available(",
    "crates/iroha_core/src/state.rs::fn untrack_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn untrack_settled_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_settled_vpn_lease(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_quote_projection(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_transition("]
  model := settle
  characterization := [settle_ok]
  effects := [settle_within]
  authority := [settle_authority]
  conservation := [settle_value]
  invariant := [settlement_accounts]

isi "iroha.instruction.v1::vpn::RefundExpiredVpnLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/vpn.rs::impl Execute for RefundExpiredVpnLease",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn refund_active_vpn_lease(",
    "crates/iroha_core/src/smartcontracts/isi/vpn.rs::fn transfer_numeric_asset_for_vpn(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_vpn_numeric_batch(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_authorization(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn aggregate(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn ensure_active_vpn_claims_available(",
    "crates/iroha_core/src/state.rs::fn untrack_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn untrack_settled_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_active_vpn_lease(",
    "crates/iroha_core/src/state.rs::fn track_settled_vpn_lease(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_quote_projection(",
    "crates/iroha_core/src/state/vpn_lease_validation.rs::fn validate_vpn_lease_transition("]
  model := refund
  characterization := [refund_ok]
  effects := [refund_within]
  authority := [refund_permissionless]
  conservation := [refund_value]
  invariant := [refund_accounts]

end Iroha.Isi.Custody.Vpn.Full
