//! Independent source and destination keys from the public controller vectors.

use super::*;
use crate::{
    AccountIdBytes, AdoptionRekey,
    tests::{SORA, bytes, list, vectors},
};

fn definition(tag: u8) -> AssetDefinitionId {
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = tag;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}

struct Case {
    table: AccountTable,
    source: IssuedDefinition<Vec<u8>>,
    balances: Vec<IssuedHolding>,
    target: IssuedDefinition<AccountId>,
    actual: Vec<(AssetId, Quantity)>,
}

fn case() -> Case {
    let data = vectors();
    let rows = list(&data, "positive");
    let old = |i: usize| bytes(&rows[i], "retired_id_hex");
    let new = |i: usize| {
        AccountId::from_id_bytes(AccountIdBytes::parse(&bytes(&rows[i], "new_id_hex")).unwrap())
    };
    let table = AdoptionRekey::new()
        .account_table([old(0), old(1), old(2)], SORA)
        .unwrap();
    let source = IssuedDefinition {
        id: definition(1),
        owner: old(1),
        spec: NumericSpec::fractional(3),
        policy: AssetBalancePolicy::Global,
        supply: "7.019".parse().unwrap(),
    };
    let target = IssuedDefinition {
        id: definition(1),
        owner: new(1),
        spec: NumericSpec::fractional(3),
        policy: AssetBalancePolicy::Global,
        supply: "7.019".parse().unwrap(),
    };
    let balances = [(0, "2.005"), (2, "5.014")]
        .into_iter()
        .map(|(i, n)| IssuedHolding {
            definition: definition(1),
            holder: old(i),
            scope: AssetBalanceScope::Global,
            amount: n.parse().unwrap(),
        })
        .collect();
    let actual = vec![
        (
            AssetId::new(definition(1), new(2)),
            "5.014".parse().unwrap(),
        ),
        (
            AssetId::new(definition(1), new(0)),
            "2.005".parse().unwrap(),
        ),
    ];
    Case {
        table,
        source,
        balances,
        target,
        actual,
    }
}

#[test]
fn reconciles_multisig_and_separate_issuer_in_any_order() {
    let c = case();
    let imported = IssuedInventory::remap(&c.table, c.source, c.balances).unwrap();
    assert_eq!(imported.definition(), &c.target);
    assert_eq!(imported.holdings().len(), 2);
    imported.reconcile(&c.target, c.actual).unwrap();
}

#[test]
fn rejects_balanced_redistribution_missing_extra_and_duplicate_target_rows() {
    let c = case();
    let imported = IssuedInventory::remap(&c.table, c.source, c.balances).unwrap();
    let [(first, first_amount), (second, second_amount)] = c.actual.as_slice() else {
        panic!("expected two rows")
    };
    for rows in [
        vec![
            (first.clone(), second_amount.clone()),
            (second.clone(), first_amount.clone()),
        ],
        vec![c.actual[0].clone()],
        vec![
            c.actual[0].clone(),
            c.actual[0].clone(),
            c.actual[1].clone(),
        ],
        vec![
            c.actual[0].clone(),
            c.actual[1].clone(),
            (
                AssetId::new(definition(2), c.target.owner.clone()),
                Quantity::one(),
            ),
        ],
    ] {
        assert_eq!(
            imported.reconcile(&c.target, rows),
            Err(InventoryError::Holdings)
        );
    }
    for wrong in [
        IssuedDefinition {
            owner: first.account().clone(),
            ..c.target.clone()
        },
        IssuedDefinition {
            spec: NumericSpec::fractional(4),
            ..c.target.clone()
        },
        IssuedDefinition {
            policy: AssetBalancePolicy::DataspaceRestricted,
            ..c.target.clone()
        },
        IssuedDefinition {
            supply: Quantity::one(),
            ..c.target.clone()
        },
        IssuedDefinition {
            id: definition(2),
            ..c.target.clone()
        },
    ] {
        assert_eq!(
            imported.reconcile(&wrong, c.actual.clone()),
            Err(InventoryError::Definition)
        );
    }
}

#[test]
fn rejects_invalid_sources_before_producing_an_inventory() {
    let c = case();
    let check = |source, rows| IssuedInventory::remap(&c.table, source, rows).unwrap_err();
    let mut wrong = c.source.clone();
    wrong.owner.clear();
    assert_eq!(check(wrong, c.balances.clone()), InventoryError::Controller);
    let mut wrong = c.source.clone();
    wrong.supply = Quantity::zero();
    assert_eq!(check(wrong, c.balances.clone()), InventoryError::Supply);
    for amount in ["-1", "0", "0.0001"] {
        let mut rows = c.balances.clone();
        rows[0].amount = amount.parse().unwrap();
        assert_eq!(check(c.source.clone(), rows), InventoryError::Quantity);
    }
    let mut rows = c.balances.clone();
    rows[0].definition = definition(2);
    assert_eq!(check(c.source.clone(), rows), InventoryError::Definition);
    let mut rows = c.balances.clone();
    rows[0].holder.clear();
    assert_eq!(check(c.source.clone(), rows), InventoryError::Controller);
    let mut rows = c.balances.clone();
    rows[0].scope = AssetBalanceScope::Dataspace(8_u64.into());
    assert_eq!(check(c.source.clone(), rows), InventoryError::Scope);
    let mut rows = c.balances;
    rows.push(rows[0].clone());
    assert_eq!(check(c.source, rows), InventoryError::Duplicate);
}

#[test]
fn distinct_restricted_buckets_for_one_owner_cannot_be_combined_or_relabelled() {
    let mut c = case();
    c.source.policy = AssetBalancePolicy::DataspaceRestricted;
    c.target.policy = AssetBalancePolicy::DataspaceRestricted;
    let owner = c.actual[1].0.account().clone();
    c.balances[1].holder = c.balances[0].holder.clone();
    for (i, row) in c.balances.iter_mut().enumerate() {
        row.scope = AssetBalanceScope::Dataspace((9 + i as u64).into());
        c.actual[1 - i].0 = AssetId::with_scope(definition(1), owner.clone(), row.scope);
    }
    let imported = IssuedInventory::remap(&c.table, c.source, c.balances).unwrap();
    imported.reconcile(&c.target, c.actual.clone()).unwrap();
    c.actual[0].0 = AssetId::new(definition(1), owner);
    assert_eq!(
        imported.reconcile(&c.target, c.actual),
        Err(InventoryError::Holdings)
    );
}
