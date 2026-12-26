//! No live state or secret material. Public single-key and multisig vectors.
use super::*;
use crate::tests::{bytes, list, vectors};
use iroha_data_model::asset::AssetBalanceScope;

fn controls() -> RetainedControlsV1 {
    RetainedControlsV1 {
        movements: [1; 32],
        authorities: [2; 32],
        wallet_rows: [3; 32],
        wallet_count: 5,
        wallet_actions: [4; 32],
    }
}

fn stage() -> IssueMigration {
    let dataset = vectors();
    let rows = list(&dataset, "positive");
    let ids: Vec<_> = rows[..3]
        .iter()
        .map(|row| bytes(row, "retired_id_hex"))
        .collect();
    let reserves = BTreeSet::from([ids[2].clone()]);
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = 1;
    let id = AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
    let definition = IssuedDefinition {
        id: id.clone(),
        owner: ids[1].clone(),
        spec: NumericSpec::fractional(2),
        policy: AssetBalancePolicy::Global,
        supply: "8.25".parse().unwrap(),
    };
    let holdings = [(0, "2.25"), (2, "6")].map(|(i, q)| IssuedHolding {
        holder: ids[i].clone(),
        definition: id.clone(),
        scope: AssetBalanceScope::Global,
        amount: q.parse().unwrap(),
    });
    let mut bad = ids.clone();
    bad.push(ids[0].clone());
    assert_eq!(
        IssueMigration::stage(
            definition.clone(),
            holdings.clone(),
            bad,
            &reserves,
            controls()
        )
        .unwrap_err(),
        MigrationRefusal::Controller
    );
    assert_eq!(
        IssueMigration::stage(
            definition.clone(),
            holdings.clone(),
            ids.clone(),
            &reserves,
            RetainedControlsV1 {
                wallet_count: 0,
                ..controls()
            }
        )
        .unwrap_err(),
        MigrationRefusal::Controls
    );
    assert_eq!(
        IssueMigration::stage(
            definition.clone(),
            holdings.clone(),
            ids.clone(),
            &BTreeSet::new(),
            controls()
        )
        .unwrap_err(),
        MigrationRefusal::Controls
    );
    IssueMigration::stage(definition, holdings, ids, &reserves, controls()).unwrap()
}

#[test]
fn exact_controller_policy_and_reserve_registration_must_survive() {
    let import = stage();
    let raw = norito::encode_canonical(import.staged()).unwrap();
    let target: MigratedIssueV1 = norito::decode_canonical(&raw).unwrap();
    let rebuilt = IssueMigration::from_projection(&target).unwrap();
    assert_eq!(rebuilt.staged(), &target);
    assert_eq!(
        import.compare(&target).unwrap(),
        <[u8; 32]>::from(Sha256::digest(&raw))
    );
    let mut mutated = target.clone();
    mutated
        .accounts
        .iter_mut()
        .find(|r| r.reserve)
        .unwrap()
        .reserve = false;
    assert_eq!(import.compare(&mutated), Err(MigrationRefusal::Controller));
    let mut mutated = target.clone();
    mutated.accounts.retain(|r| r.account != target.owner);
    assert_eq!(import.compare(&mutated), Err(MigrationRefusal::Controller));
    let mut mutated = target.clone();
    mutated.accounts[0].controller = mutated.accounts[1].controller.clone();
    assert!(IssueMigration::from_projection(&mutated).is_err());
    assert_eq!(import.compare(&mutated), Err(MigrationRefusal::Controller));
    let mut mutated = target;
    mutated.supply = "7.25".parse().unwrap();
    assert!(IssueMigration::from_projection(&mutated).is_err());
    mutated.controls.wallet_rows[0] ^= 1;
    assert_eq!(import.compare(&mutated), Err(MigrationRefusal::Controls));
}

#[test]
fn equal_supply_is_insufficient_even_with_an_identical_account_map() {
    let import = stage();
    let mut target = import.staged().clone();
    let (first, second) = target.holdings.split_at_mut(1);
    std::mem::swap(&mut first[0].1, &mut second[0].1);
    assert_eq!(
        import.compare(&target),
        Err(MigrationRefusal::Balance(InventoryError::Holdings))
    );
}
