//! Check the complete inventory against predecessor and target IDs from the published vectors.

use super::*;
use crate::{
    AccountIdBytes,
    tests::{SORA, bytes, list, rekey_with_derived, vectors},
};

fn definition(tag: u8) -> AssetDefinitionId {
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = tag;
    AssetDefinitionId::from_uuid_bytes(uuid).expect("fixture asset definition")
}

struct Inventory {
    accounts: AccountTable,
    xor: AssetDefinitionId,
    source: Vec<RetiredXorBalance>,
    target: Vec<(AssetId, Quantity)>,
    total: XorQuantity,
}

fn inventory() -> Inventory {
    let root = vectors();
    let positive = list(&root, "positive");
    let derived = list(&root, "derived");
    let xor = definition(1);
    let mut source = Vec::new();
    let mut target = Vec::new();
    // R1 owns distinct balance buckets. R3 is a multisig and D1 is a protocol account.
    for (row, scope, amount) in [
        (&positive[0], AssetBalanceScope::Global, "1.234567891"),
        (
            &positive[0],
            AssetBalanceScope::Dataspace(7_u64.into()),
            "2",
        ),
        (
            &positive[2],
            AssetBalanceScope::Dataspace(8_u64.into()),
            "3",
        ),
        (&derived[0], AssetBalanceScope::Global, "4"),
    ] {
        let id = AccountIdBytes::parse(&bytes(row, "new_id_hex")).expect("target ID");
        source.push(RetiredXorBalance {
            retired: bytes(row, "retired_id_hex"),
            definition: xor.clone(),
            scope,
            amount: amount.parse().expect("source decimal"),
        });
        target.push((
            AssetId::with_scope(xor.clone(), AccountId::from_id_bytes(id), scope),
            amount.parse().expect("target quantity"),
        ));
    }
    let accounts = rekey_with_derived(&root)
        .account_table(source.iter().map(|row| row.retired.clone()), SORA)
        .expect("valid checkpoint owners");
    Inventory {
        accounts,
        xor,
        source,
        target,
        total: "10.234567891".parse().expect("exact total"),
    }
}

#[test]
fn remap_preserves_every_bucket_and_reconciles_in_either_order() {
    let Inventory {
        accounts,
        xor,
        mut source,
        mut target,
        total,
    } = inventory();
    let result = remap_xor_balances(&accounts, &xor, &total, source.clone()).unwrap();
    assert_eq!(result.definition(), &xor);
    assert_eq!(result.total(), &total);
    assert_eq!(result.balances().len(), target.len());
    for (id, amount) in &target {
        assert_eq!(result.balances()[id].as_quantity(), amount);
    }
    result.reconcile(target.clone()).unwrap();
    source.reverse();
    target.reverse();
    assert_eq!(
        remap_xor_balances(&accounts, &xor, &total, source).unwrap(),
        result
    );
    result.reconcile(target).unwrap();
}

#[test]
fn d18_source_must_be_exactly_representable_in_network_xor() {
    let Inventory {
        accounts,
        xor,
        mut source,
        target,
        ..
    } = inventory();
    let mut row = source.remove(0);
    let total = "1.234567891".parse().unwrap();
    row.amount = Numeric::try_new(1_234_567_891_000_000_000_u64, 18).unwrap();
    let result = remap_xor_balances(&accounts, &xor, &total, [row.clone()]).unwrap();
    assert_eq!(result.balances()[&target[0].0].as_quantity(), &target[0].1);
    for units in [1, 1_234_567_891_000_000_001_u64] {
        let precise = Numeric::try_new(units, 18).unwrap();
        row.amount = precise.clone();
        assert!(matches!(
            remap_xor_balances(&accounts, &xor, &total, [row.clone()]),
            Err(XorBalanceError::Precision { asset, amount })
                if *asset == target[0].0 && amount == precise && amount.scale() == 18
        ));
        let observed = Quantity::from_canonical_numeric(precise.clone()).unwrap();
        assert!(matches!(
            result.reconcile([(target[0].0.clone(), observed)]),
            Err(XorBalanceError::Changed { amount, .. }) if amount.as_numeric() == &precise
        ));
    }
}

#[test]
fn negative_zero_wrong_asset_and_missing_mapping_are_refused() {
    let Inventory {
        accounts,
        xor,
        mut source,
        total,
        ..
    } = inventory();
    for amount in [Numeric::zero(), Numeric::from(-1_i64)] {
        let mut row = source[0].clone();
        row.amount = amount.clone();
        assert!(matches!(
            remap_xor_balances(&accounts, &xor, &total, [row]),
            Err(XorBalanceError::NonPositive { amount: rejected, .. }) if rejected == amount
        ));
    }
    let missing = source[0].retired.clone();
    assert!(matches!(
        remap_xor_balances(&AccountTable::default(), &xor, &total, [source[0].clone()]),
        Err(XorBalanceError::Accounts(errors))
            if matches!(errors.as_slice(), [RekeyRefusal::NotInAccountTable { retired }] if *retired == missing)
    ));
    source[0].definition = definition(2);
    assert!(matches!(
        remap_xor_balances(&accounts, &xor, &total, source),
        Err(XorBalanceError::WrongDefinition { expected, found })
            if expected == xor && found == definition(2)
    ));
}

#[test]
fn repeated_or_colliding_scoped_keys_never_merge() {
    let Inventory {
        mut accounts,
        xor,
        mut source,
        total,
        ..
    } = inventory();
    source.push(source[0].clone());
    assert!(matches!(
        remap_xor_balances(&accounts, &xor, &total, source.clone()),
        Err(XorBalanceError::Accounts(errors))
            if matches!(errors.as_slice(), [RekeyRefusal::DuplicateKey { .. }])
    ));
    source.pop();
    // AccountTable's constructor normally refuses this collision first.
    // Exercise the store-level guard with two distinct published predecessor keys.
    let id = accounts.new_id(&source[0].retired).unwrap();
    accounts.by_retired.insert(source[3].retired.clone(), id);
    assert!(matches!(
        remap_xor_balances(&accounts, &xor, &total, source),
        Err(XorBalanceError::Accounts(errors))
            if matches!(errors.as_slice(), [RekeyRefusal::Collision { new_id, .. }] if *new_id == id)
    ));
}

#[test]
fn a_missing_source_row_and_an_unrepresentable_total_refuse_the_whole_inventory() {
    let Inventory {
        accounts,
        xor,
        mut source,
        total,
        ..
    } = inventory();
    source.pop();
    assert!(matches!(
        remap_xor_balances(&accounts, &xor, &total, source.clone()),
        Err(XorBalanceError::TotalMismatch { expected, actual })
            if expected == total && actual == "6.234567891".parse::<XorQuantity>().unwrap()
    ));
    // Each 6 × 10^153 fits the positive signed 512-bit domain. Two do not.
    let large: Numeric = format!("6{}", "0".repeat(153)).parse().unwrap();
    source.truncate(2);
    for row in &mut source {
        row.amount = large.clone();
    }
    assert!(matches!(
        remap_xor_balances(&accounts, &xor, &total, source),
        Err(XorBalanceError::Overflow(_))
    ));
}

#[test]
fn reconciliation_refuses_duplicates_drops_new_buckets_and_equal_total_swaps() {
    let Inventory {
        accounts,
        xor,
        source,
        mut target,
        total,
    } = inventory();
    let result = remap_xor_balances(&accounts, &xor, &total, source).unwrap();
    let mut extra = target[0].clone();
    target.push(extra.clone());
    assert!(matches!(
        result.reconcile(target.clone()),
        Err(XorBalanceError::Duplicate(_))
    ));
    target.pop();
    assert!(matches!(
        result.reconcile(target[1..].iter().cloned()),
        Err(XorBalanceError::Missing(_))
    ));
    extra.0 = AssetId::with_scope(
        xor,
        extra.0.account().clone(),
        AssetBalanceScope::Dataspace(9_u64.into()),
    );
    target.push(extra);
    assert!(matches!(
        result.reconcile(target.clone()),
        Err(XorBalanceError::Unexpected(_))
    ));
    target.pop();
    let (first, rest) = target.split_at_mut(1);
    std::mem::swap(&mut first[0].1, &mut rest[0].1);
    assert!(matches!(
        result.reconcile(target.clone()),
        Err(XorBalanceError::Changed { .. })
    ));
    target[0].0 = AssetId::new(definition(2), target[0].0.account().clone());
    assert!(matches!(
        result.reconcile(target),
        Err(XorBalanceError::WrongDefinition { .. })
    ));
}
