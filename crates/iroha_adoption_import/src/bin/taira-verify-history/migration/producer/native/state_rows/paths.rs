//! Every kind of row that `smart_contract_state` can hold, each with one decision.
//!
//! The table is one map from paths to bytes, so no decoder notices a kind that the conversion
//! forgot. This list is closed: a path without a decision refuses the State and is named. No
//! program can write such a path. A contract writes only below its own digest, and the original
//! host keeps every native root from it.
//!
//! The list covers the reserved roots of the original host, and every kind that this release
//! names. The tests hold it against both.
use iroha_model_base::state_path::StatePath;

/// What the conversion does with a kind of row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::migration) enum Rule {
    /// The storage of a contract. Each record moves by itself.
    Contract,
    /// A typed rule moves the accounts in the key and in the value.
    Convert,
    /// The kind holds no account. The row goes on as it is, and the last look still searches it,
    /// except for what a caller chose.
    Carry,
    /// An original whose signatures cover its bytes. It goes on, and the last look passes it.
    Signed,
    /// The records of multisig accounts. `multisig_archive` decides about each of them.
    Multisig,
    /// No row of this kind goes on. Each one is in the list of the archive.
    Archive,
    /// The kind holds accounts and has no rule. No account of the original network can make one
    /// today: each needs a permission that nobody holds or can grant, or a decision of
    /// Parliament, or no code writes it at all. The proof for each kind is in the notes of the
    /// migration. A row of it refuses the State.
    Closed,
}
use Rule::{Archive, Carry, Closed, Convert, Multisig, Signed};

/// The native kinds. A name that ends with `/` or `_` stands for every path that begins with it,
/// and every other name stands for itself only. The first match decides.
pub(super) const KINDS: &[(&str, Rule)] = &[
    ("multisig/", Multisig),
    ("lc/", Carry),
    // Names and their renewal.
    ("sns/records/", Convert),
    ("sns/policies/", Convert),
    ("sns/auto_renew/", Convert),
    ("sns/auto_renew_cursor/v1", Carry),
    ("faucet_claim_consumed_v1/", Convert),
    // UID rules and the links to an institution.
    ("asset_uid_policy_v1/", Convert),
    ("asset_uid_binding_v1/", Convert),
    ("asset_uid_usage_v1/", Convert),
    ("asset_uid_enrollment_v1/", Convert),
    ("asset_uid_system_v1/", Convert),
    ("asset_uid_reader_v1/", Convert),
    ("asset_fi_v1/", Convert),
    ("asset_fi_link_attestation_v1/", Convert),
    ("asset_fi_link_v1/", Convert),
    ("sc/native/asset_fi_transfer_receipt_v1/", Convert),
    ("sc/native/asset_escrow_scope_v1/", Carry),
    ("asset_lock_control_v1/", Carry),
    // Retail limits. The attestation of an identity is signed over the old account.
    ("retail_day_policy_v1/", Convert),
    ("retail_day_activation_v1/", Convert),
    ("retail_day_usage_v1/", Carry),
    ("retail_day_monetary_operation_v1/", Convert),
    ("retail_day_identity_v1/", Archive),
    ("retail_fee_", Closed),
    // `SoraFS`.
    ("sorafs_pin_accounting_v1/authority/", Convert),
    ("sorafs_pin_accounting_v1/global", Carry),
    ("sorafs_pin_accounting_v1/lineage/", Carry),
    ("sorafs_pin_accounting_v1/expiry/", Carry),
    ("sorafs_pin_accounting_v1/status/", Carry),
    ("da_ingest_quota_v1/authority/", Convert),
    ("sorafs/provider_admission/", Convert),
    ("sorafs/post_genesis_bootstrap/record", Carry),
    ("sorafs/repair/certificate", Signed),
    ("sorafs_reserve_state_v1", Convert),
    ("sorafs_reserve_provider_v1_", Convert),
    ("sorafs_reserve_movement_v1_", Convert),
    ("sorafs_reserve_event_v1_", Convert),
    ("sorafs_reserve_appeal_v1_", Convert),
    ("sorafs_repair_", Archive),
    ("sorafs_orderbook_", Closed),
    ("sorafs_moderation_", Closed),
    ("sorafs_pop_", Closed),
    ("sorafs_proof_outcome_", Closed),
    ("sorafs_reputation_", Closed),
    ("sorafs_stream_token_", Closed),
    ("sorafs_final_promotion_", Closed),
    ("sorafs_topology_authority_", Closed),
    ("sorafs_release_manifest_authority_", Closed),
    // Decisions of the network about its own runtime.
    ("runtime/taira_time_ironwood/certificate", Signed),
    (
        "runtime/taira_keyed_state/host_profile_cutover/certificate",
        Carry,
    ),
    (
        "runtime/taira_keyed_state/kernel_adoption/certificate",
        Carry,
    ),
    (
        "runtime/taira_keyed_state/parliament_activation/certificate",
        Carry,
    ),
    (
        "runtime/taira_keyed_state/profile_cutover/certificate",
        Carry,
    ),
    // A sealed transaction is signed for the old network. Nobody can reveal it here.
    ("sealed_tx_commitment_", Archive),
    // Leases of a fee sponsor for a data space. Every sponsor can register one for its own
    // program, and no production code spends it.
    ("pkdeploy_verified_fee_sponsor_vault_allocation_", Archive),
    ("pkdeploy_fee_sponsor_vault_allocation_", Archive),
    // The original host reserves these roots, and no code of it writes one.
    ("pkdeploy_verified_lane_relay_", Closed),
    ("pkdeploy_verified_nexus_fee_budget_", Closed),
    ("VerifiedLaneRelays/", Closed),
    ("merge_execution_batch_applied_", Closed),
    ("merge_execution_lane_applied_", Closed),
    ("merge_lane_frontier_v1_", Closed),
    ("queue_plan_", Closed),
    ("nexus_fee_receipt_settled_", Closed),
    ("nexus_fee_settlement_settled_", Closed),
];

/// The two states below the digest of a contract that only the network writes.
const FEES: [&str; 2] = ["ValidationFeeRewards", "ValidationFeeConversion"];

/// The decision for a path, or nothing if no release that this conversion knows writes it.
pub(in crate::migration) fn rule(path: &StatePath) -> Option<Rule> {
    let text = path.as_ref();
    if let Some((_, rule)) = KINDS.iter().find(|(kind, _)| covers(kind, text)) {
        return Some(*rule);
    }
    match text.split('/').collect::<Vec<_>>()[..] {
        ["sc", "native", ..] => None,
        ["sc", _, state, ..] if FEES.contains(&state) => Some(Closed),
        ["sc", _, ..] => Some(Rule::Contract),
        _ => None,
    }
}

fn covers(kind: &str, text: &str) -> bool {
    if kind.ends_with(['/', '_']) {
        text.starts_with(kind)
    } else {
        text == kind
    }
}

#[cfg(test)]
#[path = "paths/tests.rs"]
mod tests;
