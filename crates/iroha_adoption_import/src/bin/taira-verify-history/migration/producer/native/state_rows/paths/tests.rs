use super::*;

/// The roots that the original host keeps from every contract: both lists in its
/// `smartcontracts/ivm/host.rs`, lines 190 to 239, with the constants written out.
const RESERVED: [&str; 45] = [
    "multisig/",
    "sc/native/asset_escrow_scope_v1/",
    "asset_lock_control_v1/",
    "retail_day_policy_v1/",
    "asset_fi_v1/",
    "asset_fi_link_attestation_v1/",
    "asset_fi_link_v1/",
    "asset_uid_enrollment_v1/",
    "asset_uid_system_v1/",
    "asset_uid_reader_v1/",
    "asset_uid_policy_v1/",
    "asset_uid_binding_v1/",
    "asset_uid_usage_v1/",
    "retail_day_activation_v1/",
    "retail_day_identity_v1/",
    "retail_day_usage_v1/",
    "retail_day_monetary_operation_v1/",
    "sorafs_final_promotion_authority_v1/",
    "sorafs_final_promotion_account_custody_v1/",
    "sorafs_stream_token_custody_v1/",
    "sorafs_stream_token_operation_v1/",
    "sorafs_stream_token_gateway_v1/",
    "sorafs/provider_admission/",
    "sc/",
    "da_ingest_quota_v1/",
    "faucet_claim_consumed_v1/",
    "merge_execution_batch_applied_",
    "merge_execution_lane_applied_",
    "merge_lane_frontier_v1_",
    "queue_plan_admission_v2_",
    "queue_plan_pending_obligation_v1_",
    "queue_plan_pending_route_member_v1_",
    "queue_plan_pending_signed_alias_member_v1_",
    "queue_plan_signed_alias_terminal_v1_",
    "nexus_fee_receipt_settled_",
    "nexus_fee_settlement_settled_",
    "sealed_tx_commitment_",
    "pkdeploy_verified_lane_relay_",
    "pkdeploy_verified_nexus_fee_budget_",
    "pkdeploy_verified_fee_sponsor_vault_allocation_",
    "pkdeploy_fee_sponsor_vault_allocation_usage_",
    "pkdeploy_fee_sponsor_vault_allocation_settled_usage_",
    "VerifiedLaneRelays/",
    // The host does not list the two kinds that `runtime` and `sns` write.
    "sns/auto_renew/",
    "lc/",
];

/// Names in the lists of this release that are no kind of this table, or only of a test.
const OTHER: [&str; 7] = [
    "blocks.data.eviction-v1",
    "blocks.index.eviction-v1",
    "committed.replay.v1",
    "iroha.fastpq.balance-key.v1",
    "sc/contract/sorafs_reserve_state_v1",
    "user/sorafs_reserve_state_v1",
    "retail_fee_receipts_v1/test",
];

/// Kinds that only this release writes. A row of one in the original State is an error.
const NEW: [&str; 4] = [
    "sc/native/parliament_citizen_v1/",
    "sc/native/payment_return_v1/",
    "sorafs_pin_accounting_v1/recycle_cursor",
    "sorafs_pin_accounting_v1/replication/",
];

fn decided(text: &str) -> Option<Rule> {
    rule(&text.parse().unwrap())
}

/// One path of a kind.
fn sample(kind: &str) -> String {
    if kind.ends_with(['/', '_']) {
        format!("{kind}00")
    } else {
        kind.to_owned()
    }
}

fn known(kind: &str) -> bool {
    decided(&sample(kind)).is_some() || KINDS.iter().any(|(listed, _)| listed.starts_with(kind))
}

#[test]
fn every_native_kind_of_both_releases_has_a_decision() {
    for kind in RESERVED {
        assert!(known(kind), "{kind}");
    }
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../iroha_core/src/state/state_table_inventory_domains.rs"
    ));
    let mut seen = 0;
    for list in [
        "Reserved native storage-key prefixes",
        "Prefixes and derivations of State storage keys",
    ] {
        let (_, rest) = source.split_once(list).expect(list);
        let (_, rest) = rest.split_once("literals: &[").expect(list);
        let (names, _) = rest.split_once("],").expect(list);
        for line in names.lines().map(str::trim).filter(|line| !line.is_empty()) {
            let name = line
                .strip_prefix("r\"")
                .and_then(|line| line.strip_suffix("\","))
                .expect(line);
            if NEW.contains(&name) {
                assert_eq!(decided(&sample(name)), None, "{name}");
            } else if !OTHER.contains(&name) {
                assert!(known(name), "{name}");
            }
            seen += 1;
        }
    }
    // Both lists together had 45 names when this was written.
    assert!(seen >= 45, "{seen}");
}

#[test]
fn each_kind_of_the_reviewed_state_has_the_decision_that_was_made_for_it() {
    for (path, expected) in [
        ("asset_fi_v1/a/b", Convert),
        ("faucet_claim_consumed_v1/a", Convert),
        ("lc/a", Carry),
        ("multisig/account/a", Multisig),
        ("runtime/taira_time_ironwood/certificate", Signed),
        ("sorafs/repair/certificate", Signed),
        ("sorafs/provider_admission/council/history_bytes", Convert),
        ("sorafs_pin_accounting_v1/authority/a", Convert),
        ("sorafs_pin_accounting_v1/status/retired/a", Carry),
        ("sorafs_repair_task_v1_a", Archive),
        ("sealed_tx_commitment_a", Archive),
        ("sorafs_orderbook_policy_v1", Closed),
        ("sc/aa/ValidationFeeRewards/a", Closed),
        ("sc/aa/ValidationFeeConversion", Closed),
        ("sc/aa/ValidationFee", Rule::Contract),
        ("sc/aa", Rule::Contract),
        ("sc/aa/Map/00/00", Rule::Contract),
    ] {
        assert_eq!(decided(path), Some(expected), "{path}");
    }
}

#[test]
fn a_path_outside_the_list_has_no_decision() {
    for path in [
        "future/row",
        "lc",
        "sc",
        "sc/native",
        "sc/native/other_v1/a",
        "sns/other/a",
        "sns/auto_renew_cursor/v2",
        "asset_uid_policy_v2/a",
        "sorafs/repair/certificate/a",
        "sorafs_reserve_state_v1/a",
        "sorafs_reserve_other_v1_a",
        "runtime/taira_keyed_state/other/certificate",
        "retail_day_policy_v2/a",
        "da_ingest_quota_v1/other/a",
    ] {
        assert_eq!(decided(path), None, "{path}");
    }
}

#[test]
fn no_kind_hides_behind_an_earlier_one() {
    for (at, (kind, rule)) in KINDS.iter().enumerate() {
        let path = sample(kind);
        let first = KINDS.iter().position(|(kind, _)| covers(kind, &path));
        assert_eq!(first, Some(at), "{kind}");
        assert_eq!(decided(&path), Some(*rule), "{kind}");
    }
}
