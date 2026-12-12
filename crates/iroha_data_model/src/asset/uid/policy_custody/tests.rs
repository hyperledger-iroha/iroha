//! Canonical UID graph parity and original allocation refusals.

use super::*;
use crate::{
    account::{MultisigMember, MultisigPolicy},
    amx_prepare_streaming_allocations::with_nth_exact_allocation_denial,
};
use iroha_crypto::{Algorithm, KeyPair};

fn fixture() -> AssetUidPolicyV1 {
    let key = |seed| {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    };
    let multi = AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            vec![
                MultisigMember::new(key(11), 1).unwrap(),
                MultisigMember::new(key(22), 2).unwrap(),
            ],
        )
        .unwrap(),
    );
    AssetUidPolicyV1 {
        asset_definition_id: crate::sccp::escrow::sccp_taira_xor_asset_definition_id(),
        uid: [9; 32],
        revision: 17,
        accounts: BTreeSet::from([AccountId::new(key(3)), multi]),
        holding_limit: Some(125_u32.into()),
        daily_window: AssetUidDailyWindowV1::JerusalemDay,
        daily_spend_limit: None,
        daily_outgoing_limit: Some(80_u32.into()),
    }
}

#[test]
fn sccp_uid_roster_usage_and_limits_replay_with_original_controls() {
    let policy = fixture();
    let bytes = norito::encode_canonical(&policy).unwrap();
    assert_eq!(
        norito::decode_canonical::<AssetUidPolicyV1>(&bytes).unwrap(),
        policy
    );
    let pool = AllocationBudget::new(1 << 20);
    let foreign = AllocationBudget::new(1 << 20);
    let mut credit = pool
        .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
        .unwrap();
    let mut controls = PreparedDecodeWorkspace::from_reservation(&pool, &mut credit).unwrap();
    let baseline = pool.reserved_bytes();
    assert!(matches!(
        AllocatedAssetUidPolicyV1::decode(&bytes, &foreign, Some(&mut controls)),
        Err(Refusal::Decode(PreparedDecodeError::Scope(
            PreparedDecodeScopeError::ForeignPool
        )))
    ));
    let row = AllocatedAssetUidPolicyV1::decode(&bytes, &pool, Some(&mut controls)).unwrap();
    row.validate_shape().unwrap();
    assert_eq!(row.uid, policy.uid);
    assert_eq!(row.asset_definition_id, policy.asset_definition_id);
    assert_eq!(row.revision, policy.revision);
    assert_eq!(row.daily_window, policy.daily_window);
    assert!(
        row.members()
            .map(AssetId::account)
            .eq(policy.accounts.iter())
    );
    assert!(policy.accounts.iter().all(|id| row.contains(id)));
    assert!(row.accounts.0.belongs_to(&pool));
    assert!(
        row.accounts
            .0
            .as_slice()
            .iter()
            .all(|member| member._custody.belongs_to(&pool))
    );
    assert_eq!(
        row.holding_limit.as_ref().unwrap().get(),
        policy.holding_limit.as_ref().unwrap()
    );
    assert!(row.holding_limit.as_ref().unwrap().belongs_to(&pool));
    assert!(row.daily_spend_limit.is_none());
    assert_eq!(
        row.daily_outgoing_limit.as_ref().unwrap().get(),
        policy.daily_outgoing_limit.as_ref().unwrap()
    );
    assert!(pool.reserved_bytes() > baseline);
    drop(row);
    assert_eq!(pool.reserved_bytes(), baseline);
    let usage = AssetUidUsageV1 {
        asset_definition_id: policy.asset_definition_id,
        uid: policy.uid,
        daily_window: policy.daily_window,
        day_start_ms: 123,
        spend_amount: 5_u32.into(),
        outgoing_amount: 7_u32.into(),
    };
    let bytes = norito::encode_canonical(&usage).unwrap();
    assert_eq!(
        norito::decode_canonical::<AssetUidUsageV1>(&bytes).unwrap(),
        usage
    );
    let row = AllocatedAssetUidUsageV1::decode(&bytes, &pool, Some(&mut controls)).unwrap();
    assert_eq!(row.asset_definition_id, usage.asset_definition_id);
    assert_eq!(row.uid, usage.uid);
    assert_eq!(row.daily_window, usage.daily_window);
    assert_eq!(row.day_start_ms, usage.day_start_ms);
    assert_eq!(row.spend_amount.get(), &usage.spend_amount);
    assert_eq!(row.outgoing_amount.get(), &usage.outgoing_amount);
    assert!(row.spend_amount.belongs_to(&pool) && row.outgoing_amount.belongs_to(&pool));
    drop(row);
    assert_eq!(pool.reserved_bytes(), baseline);
    drop(controls);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn sccp_uid_graph_refusals_retain_exact_cause_and_cancel_partial_allocations() {
    let policy = fixture();
    let bytes = norito::encode_canonical(&policy).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let demand = PreparedDecodeWorkspace::allocation_layouts()
        .iter()
        .map(std::alloc::Layout::size)
        .sum::<usize>();
    let held = pool.try_reserve_bytes(pool.limit_bytes() - demand).unwrap();
    assert!(matches!(
        AllocatedAssetUidPolicyV1::decode(&bytes[..4], &pool, None),
        Err(Refusal::Decode(PreparedDecodeError::Codec(_)))
    ));
    assert!(matches!(
        AllocatedAssetUidPolicyV1::decode(&bytes, &pool, None),
        Err(Refusal::Decode(PreparedDecodeError::Destination(
            Error::Allocation(iroha_allocation::ChargedBufferError::Admission(_))
        )))
    ));
    assert_eq!(pool.reserved_bytes(), held.remaining_bytes());
    drop(held);
    let layout = std::alloc::Layout::array::<Member>(policy.accounts.len()).unwrap();
    let (result, refused) = with_nth_exact_allocation_denial(layout, 0, || {
        AllocatedAssetUidPolicyV1::decode(&bytes, &pool, None)
    });
    assert!(refused);
    assert!(
        matches!(result, Err(Refusal::Decode(PreparedDecodeError::Destination(Error::Allocation(
        iroha_allocation::ChargedBufferError::Allocator {requested_bytes})))) if requested_bytes == layout.size())
    );
    assert_eq!(pool.reserved_bytes(), 0);
    let mut damaged = bytes.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(AllocatedAssetUidPolicyV1::decode(&damaged, &pool, None).is_err());
    assert!(AllocatedAssetUidPolicyV1::decode(&bytes, &pool, None).is_ok());
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn sccp_uid_institutional_rows_preserve_schema_and_controller_custody() {
    let pool = AllocationBudget::new(1 << 20);
    let policy = fixture();
    for account in policy.accounts {
        let fi = AssetFiV1 {
            asset_definition_id: policy.asset_definition_id.clone(),
            fi_account_id: account.clone(),
            revision: 2,
            enabled: true,
        };
        let system = AssetUidSystemAccountV1 {
            asset_definition_id: policy.asset_definition_id.clone(),
            account_id: account.clone(),
            revision: 3,
            enabled: false,
        };
        let f = norito::encode_canonical(&fi).unwrap();
        let s = norito::encode_canonical(&system).unwrap();
        assert_eq!(norito::decode_canonical::<AssetFiV1>(&f).unwrap(), fi);
        assert_eq!(
            norito::decode_canonical::<AssetUidSystemAccountV1>(&s).unwrap(),
            system
        );
        assert!(AllocatedAssetEnrollmentV1::decode_fi(&s, &pool, None).is_err());
        assert!(AllocatedAssetEnrollmentV1::decode_system(&f, &pool, None).is_err());
        for (row, revision, enabled) in [
            (
                AllocatedAssetEnrollmentV1::decode_fi(&f, &pool, None).unwrap(),
                fi.revision,
                true,
            ),
            (
                AllocatedAssetEnrollmentV1::decode_system(&s, &pool, None).unwrap(),
                system.revision,
                false,
            ),
        ] {
            assert!(row.account.belongs_to(&pool));
            assert_eq!(row.account.get(), &account);
            assert_eq!(row.asset_definition_id, policy.asset_definition_id);
            assert_eq!(row.revision, revision);
            assert_eq!(row.enabled, enabled);
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
