//! Account rekey must preserve ledger-observed offline incarnation custody.
use super::*;
use crate::kagemusha_wallet_v1::{self as wallet, CredentialRecord, Registration, wsv::WsvLedger};
use iroha_data_model::{
    asset::{Asset, AssetBalancePolicy, AssetBalanceScope},
    kagemusha::{
        KagemushaWalletAbandonmentV1, KagemushaWalletActivationV1, KagemushaWalletSchemeV1,
        KagemushaWalletUnloadClaimV1, kagemusha_wallet_account_digest_v1,
    },
    nexus::AxtAssetIncarnationV1,
    permission::Permissions,
};
use iroha_executor_data_model::permission::asset_definition::CanManageKagemushaWallet;
use iroha_primitives::numeric::{Numeric, NumericSpec};

fn fixture<T>(name: &str) -> T
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    let values: norito::json::Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/kagemusha/wallet_v1_vectors.json"
    )))
    .unwrap();
    let row = values["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["type"].as_str() == Some(name))
        .unwrap();
    let bytes = hex::decode(row["canonical_hex"].as_str().unwrap()).unwrap();
    norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

#[test]
fn rekey_retains_observed_incarnation_and_unused_abandonment_releases_only_that_guard() {
    let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
    let unload: KagemushaWalletUnloadClaimV1 = fixture("KagemushaWalletUnloadClaimV1");
    let old_account = unload.account;
    assert_eq!(
        activation.credential.body.account_digest,
        kagemusha_wallet_account_digest_v1(&old_account).unwrap()
    );
    let reserve = AccountId::new(
        KeyPair::from_seed(vec![95; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let new_account = new_account_id(&checked_keypair());
    let registration = Registration {
        scheme: fixture::<KagemushaWalletSchemeV1>("KagemushaWalletSchemeV1"),
        asset: activation.asset.clone(),
        reserve: reserve.clone(),
        balance_scope: AssetBalanceScope::Global,
    };
    let definition = AssetDefinition::new(
        registration.asset.asset.clone(),
        "offline rekey test",
        NumericSpec::fractional(registration.asset.scale),
        AssetBalancePolicy::Global,
        None,
    )
    .build(&old_account);
    let asset_id = AssetId::of(registration.asset.asset.clone(), old_account.clone());
    let amount =
        Quantity::from_canonical_numeric(Numeric::new(1000, registration.asset.scale)).unwrap();
    let mut world = World::with_assets(
        [],
        [&old_account, &reserve]
            .into_iter()
            .map(|id| Account::new(id.clone()).build(id)),
        [definition],
        [Asset::new(asset_id.clone(), amount)],
        [],
    );
    world.axt_asset_incarnations.insert(
        registration.asset.asset.clone(),
        AxtAssetIncarnationV1::try_from_bytes(registration.asset.asset_incarnation).unwrap(),
    );
    world.account_permissions.insert(
        reserve.clone(),
        Permissions::from_iter([CanManageKagemushaWallet {
            asset_definition: registration.asset.asset.clone(),
        }
        .into()]),
    );
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    state.network_id = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(Hash::prehashed(registration.scheme.network_id)),
    );
    let header = BlockHeader::new(1_u64.try_into().unwrap(), None, None, 1000, 0);
    let mut block = state.block(header);
    let invocation = Hash::new(b"offline-incarnation-rekey-guard");
    let mut tx = block.transaction_for_fastpq_testing(invocation);
    tx.current_network_entrypoint_hash = Some(HashOf::from_untyped_unchecked(invocation));
    WsvLedger::new(&mut tx, &reserve)
        .unwrap()
        .register(&registration)
        .unwrap();
    WsvLedger::new(&mut tx, &old_account)
        .unwrap()
        .retain_credential(&CredentialRecord {
            credential: activation.credential,
            certificates: activation.certificates,
        })
        .unwrap();
    let rows = tx
        .world
        .kagemusha_wallet_ledger
        .iter()
        .map(|(key, value)| (*key, value.clone()))
        .collect::<BTreeMap<_, _>>();
    let old_value = tx.world.accounts.get(&old_account).cloned().unwrap();
    let old_asset = tx.world.assets.get(&asset_id).cloned().unwrap();
    let error = rekey_account_id(&mut tx, &old_account, &new_account, None).unwrap_err();
    assert!(
        error.to_string().contains("ledger-observed KAGEMUSHA"),
        "unexpected rekey refusal: {error}"
    );
    assert_eq!(tx.world.accounts.get(&old_account), Some(&old_value));
    assert!(tx.world.accounts.get(&new_account).is_none());
    assert_eq!(tx.world.assets.get(&asset_id), Some(&old_asset));
    assert_eq!(
        tx.world
            .kagemusha_wallet_ledger
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect::<BTreeMap<_, _>>(),
        rows
    );

    let abandonment: KagemushaWalletAbandonmentV1 = fixture("KagemushaWalletAbandonmentV1");
    assert_eq!(
        abandonment.control.body.wallet_id,
        activation.credential.body.wallet_id
    );
    wallet::abandon(
        &mut WsvLedger::new(&mut tx, &old_account).unwrap(),
        &abandonment,
    )
    .unwrap();
    assert!(!wallet::account_has_unresolved_wallet(tx.world(), &old_account).unwrap());
    // The normal target-existence check still applies. This demonstrates release
    // of only the offline guard, without pretending abandonment grants rekey authority.
    let error = rekey_account_id(&mut tx, &old_account, &reserve, None).unwrap_err();
    assert!(
        error.to_string().contains("already exists"),
        "unexpected normal rekey refusal: {error}"
    );
    assert_eq!(tx.world.accounts.get(&old_account), Some(&old_value));
    assert_eq!(tx.world.assets.get(&asset_id), Some(&old_asset));
}
