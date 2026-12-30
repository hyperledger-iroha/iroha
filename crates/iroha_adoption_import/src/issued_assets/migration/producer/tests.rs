//! Public rekey vectors only. No operator inputs, signing or ledger writes.
use super::*;
use crate::{
    AccountIdBytes,
    issued_assets::{IssuedDefinition, IssuedHolding},
    tests::{bytes, list, vectors},
};

fn definition(tag: u8) -> AssetDefinitionId {
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = tag;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}

fn permission(name: &str, id: &AssetDefinitionId) -> Permission {
    let payload = Json::from_raw_json(format!(r#"{{"asset_definition":"{id}"}}"#)).unwrap();
    Permission::new(name.into(), payload)
}

pub(super) fn example() -> Readback {
    let data = vectors();
    let rows = list(&data, "positive");
    let old = |i: usize| bytes(&rows[i], "retired_id_hex");
    let current = |i: usize| {
        AccountId::from_id_bytes(AccountIdBytes::parse(&bytes(&rows[i], "new_id_hex")).unwrap())
    };
    let source = IssuedDefinition {
        id: definition(1),
        owner: old(1),
        spec: NumericSpec::fractional(2),
        policy: AssetBalancePolicy::Global,
        supply: "8.25".parse().unwrap(),
    };
    let balances = [(0, "2.25"), (3, "6")].map(|(i, qty)| IssuedHolding {
        definition: source.id.clone(),
        holder: old(i),
        scope: AssetBalanceScope::Global,
        amount: qty.parse().unwrap(),
    });
    let controls = RetainedControlsV1 {
        movements: [1; 32],
        authorities: [2; 32],
        wallet_rows: [3; 32],
        wallet_count: 2,
        wallet_actions: [4; 32],
    };
    let stage = IssueMigration::stage(
        source,
        balances,
        (0..4).map(old),
        &BTreeSet::from([old(3)]),
        controls,
    )
    .unwrap();
    let mut grants = vec![
        (current(2), permission(MINT, &definition(1))),
        (current(3), permission(MANAGE, &definition(1))),
    ];
    grants.sort();
    (stage.staged().clone(), grants)
}

fn storage(issue: &MigratedIssueV1, grants: &[(AccountId, Permission)]) -> FinancialStoreV1 {
    norito::decode_canonical(&produce(issue, grants).unwrap()).unwrap()
}

#[test]
fn native_rows_round_trip_without_source_records() {
    let (issue, grants) = example();
    let raw = produce(&issue, &grants).unwrap();
    let store = storage(&issue, &grants);
    assert_eq!(store.account_controllers.len(), 4);
    assert_eq!(store.assets.len(), 2);
    assert_eq!(store.reserves.len(), 1);
    assert_eq!(store.account_permissions.len(), 2);
    assert_eq!(store.definition.1.owned_by, issue.owner);
    assert_eq!(store.definition.1.total_quantity, issue.supply);
    for (key, q) in &issue.holdings {
        assert_eq!(store.assets[key].as_ref(), q);
    }
    for (who, p) in &grants {
        assert!(store.account_permissions[who].contains(p));
        assert!(matches!(
            store.account_controllers[who],
            AccountController::Multisig(_)
        ));
    }
    assert_ne!(raw, norito::encode_canonical(&issue).unwrap());
    assert_eq!(produce(&issue, &grants).unwrap(), raw);
    verify_readback(&issue, &grants, &raw).unwrap();
    assert_eq!(readback(&raw).unwrap(), (issue, grants));
}

#[test]
fn changed_distribution_and_delegates_fail_even_if_the_store_is_self_consistent() {
    let (issue, grants) = example();
    let store = storage(&issue, &grants);
    let reject = |changed: &FinancialStoreV1| {
        let encoded = norito::encode_canonical(changed).unwrap();
        readback(&encoded).unwrap();
        assert_eq!(
            verify_readback(&issue, &grants, &encoded),
            Err(ProducerError::Readback)
        );
    };
    let mut changed = store.clone();
    let (a, b) = (&issue.holdings[0], &issue.holdings[1]);
    changed
        .assets
        .insert(a.0.clone(), AssetValue::new(b.1.clone()));
    changed
        .assets
        .insert(b.0.clone(), AssetValue::new(a.1.clone()));
    reject(&changed);
    let mut changed = store.clone();
    let mint = grants.iter().find(|(_, p)| p.name() == MINT).unwrap();
    let transferred = changed.account_permissions.remove(&mint.0).unwrap();
    changed
        .account_permissions
        .insert(issue.owner.clone(), transferred);
    reject(&changed);
    let mut changed = store.clone();
    changed.definition.1.owned_by = mint.0.clone();
    reject(&changed);
    let mut changed = store;
    changed.controls.authorities[0] ^= 1;
    reject(&changed);
}

#[test]
fn rejects_orphaned_and_inconsistent_native_rows() {
    let (issue, grants) = example();
    let store = storage(&issue, &grants);
    let reject = |edit: fn(&mut FinancialStoreV1)| {
        let mut s = store.clone();
        edit(&mut s);
        assert!(readback(&norito::encode_canonical(&s).unwrap()).is_err());
    };
    reject(|s| {
        s.account_controllers.remove(&s.definition.1.owned_by);
    });
    reject(|s| {
        s.assets.pop_first();
    });
    reject(|s| {
        s.definition.1.total_quantity = Quantity::zero();
    });
    reject(|s| {
        s.controls.wallet_rows = [0; 32];
    });
    reject(|s| {
        s.reserves.clear();
    });
    reject(|s| {
        s.account_permissions
            .insert(s.definition.1.owned_by.clone(), Permissions::new());
    });
    reject(|s| {
        let mut owners = s.account_controllers.values_mut();
        std::mem::swap(owners.next().unwrap(), owners.next().unwrap());
    });
    reject(|s| {
        let key = s.reserves.pop_first().unwrap();
        s.reserves
            .insert(AssetId::new(definition(2), key.account().clone()));
    });
    reject(|s| {
        let key = s.reserves.pop_first().unwrap();
        s.reserves.insert(AssetId::with_scope(
            definition(1),
            key.account().clone(),
            AssetBalanceScope::Dataspace(7_u64.into()),
        ));
    });
    reject(|s| {
        let (key, value) = s.assets.pop_first().unwrap();
        s.assets
            .insert(AssetId::new(definition(2), key.account().clone()), value);
    });
    reject(|s| {
        s.definition.1.spec = NumericSpec::fractional(1);
    });
    reject(|s| {
        s.definition.1.balance_scope_policy = AssetBalancePolicy::DataspaceRestricted;
    });
}

#[test]
fn rejects_ambiguous_inputs_and_privilege_changes() {
    let (issue, grants) = example();
    let mut wrong = grants.clone();
    wrong.reverse();
    assert!(produce(&issue, &wrong).is_err());
    wrong = grants.clone();
    wrong.push(wrong[1].clone());
    assert!(produce(&issue, &wrong).is_err());
    wrong = grants.clone();
    wrong.retain(|(_, p)| p.name() != MANAGE);
    assert!(produce(&issue, &wrong).is_err());
    for p in [
        permission(MANAGE, &definition(2)),
        permission(MINT, &definition(1)),
        permission("CanTransferAssetWithDefinition", &definition(1)),
    ] {
        wrong = grants.clone();
        wrong
            .iter_mut()
            .find(|(_, p)| p.name() == MANAGE)
            .unwrap()
            .1 = p;
        assert!(produce(&issue, &wrong).is_err());
    }
    let data = vectors();
    let other = &list(&data, "positive")[4];
    wrong = grants.clone();
    wrong[0].0 =
        AccountId::from_id_bytes(AccountIdBytes::parse(&bytes(other, "new_id_hex")).unwrap());
    wrong.sort();
    assert!(produce(&issue, &wrong).is_err());
    let mut wrong = issue.clone();
    wrong.holdings.push(issue.holdings[0].clone());
    assert!(produce(&wrong, &grants).is_err());
    let mut wrong = issue.clone();
    wrong.accounts.swap(0, 1);
    assert!(produce(&wrong, &grants).is_err());
    let mut wrong = issue;
    wrong.accounts[0].retired[0] ^= 1;
    assert!(produce(&wrong, &grants).is_err());
}

#[test]
fn reserves_survive_zero_balances_and_never_infer_a_data_space() {
    let (mut issue, mut grants) = example();
    let reserve = issue
        .accounts
        .iter()
        .find(|a| a.reserve)
        .unwrap()
        .account
        .clone();
    issue.holdings.retain(|(key, _)| key.account() != &reserve);
    issue.supply = issue.holdings[0].1.clone();
    let key = AssetId::new(issue.id.clone(), reserve);
    let store = storage(&issue, &grants);
    assert!(store.reserves.contains(&key) && !store.assets.contains_key(&key));
    issue.policy = AssetBalancePolicy::DataspaceRestricted;
    let holder = issue.holdings[0].0.account().clone();
    issue.holdings[0].0 = AssetId::with_scope(
        issue.id.clone(),
        holder,
        AssetBalanceScope::Dataspace(7_u64.into()),
    );
    assert_eq!(produce(&issue, &grants), Err(ProducerError::Storage));
    for row in &mut issue.accounts {
        row.reserve = false;
    }
    issue.controls.wallet_count = 0;
    grants.retain(|(_, p)| p.name() != MANAGE);
    let target = produce(&issue, &grants).unwrap();
    assert_eq!(readback(&target).unwrap(), (issue, grants));
}

#[test]
fn rejects_wrong_type_truncation_appended_data_and_oversize() {
    let (issue, grants) = example();
    let mut raw = produce(&issue, &grants).unwrap();
    assert!(readback(&[]).is_err());
    assert!(readback(&raw[..raw.len() - 1]).is_err());
    assert!(readback(&norito::encode_canonical(&issue).unwrap()).is_err());
    raw.push(0);
    assert!(readback(&raw).is_err());
    assert!(readback(&vec![0; IMAGE_LIMIT + 1]).is_err());
}
