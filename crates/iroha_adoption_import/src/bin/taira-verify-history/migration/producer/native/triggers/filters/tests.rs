use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::address::ChainDiscriminantGuard;

fn fixture(seed: u8, addresses: &mut Map) -> (AccountController, AccountId) {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let old = AccountController::Single(key.public_key().clone());
    let literal =
        retired_literal(&predecessor_id_bytes(&old).unwrap(), TAIRA_DISCRIMINANT).unwrap();
    let id = AccountId::new(key.public_key().clone());
    addresses.insert(literal, id.to_string());
    (old, id)
}
fn text<T: norito::NoritoSerialize>(v: &T) -> String {
    let mut out = String::new();
    json::write_canonical_base64_json(v, &mut out);
    out
}
#[test]
fn asset_data_and_manifest_keep_owner_definition_scope_both_endpoints_and_mask() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (src, a) = fixture(12, &mut addresses);
    let (dst, b) = fixture(15, &mut addresses);
    let def: AssetDefinitionId = AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap();
    let asset = RetiredAsset {
        account: src.clone(),
        definition: def.clone(),
        scope: AssetBalanceScope::Global,
    };
    let filter = RetiredData::Asset(RetiredAssetFilter {
        id_matcher: Some(asset),
        asset_definition_matcher: Some(def.clone()),
        transfer_source_account_matcher: Some(src),
        transfer_destination_account_matcher: Some(dst),
        event_set: AssetEventSet::Transferred,
    });
    let expected = DataEventFilter::Asset(
        AssetEventFilter::new()
            .for_asset(AssetId::new(def.clone(), a.clone()))
            .for_asset_definition(def)
            .for_transfer_source_account(a)
            .for_transfer_destination_account(b)
            .for_events(AssetEventSet::Transferred),
    );
    let raw = text(&filter);
    assert_eq!(
        action("data_triggers", &raw, &addresses).unwrap(),
        Some(text(&expected))
    );
    assert_eq!(action("data_triggers", &raw, &Map::new()), Err(901));
    let wrapped = RetiredBox::Data(filter);
    assert_eq!(
        manifest(&text(&wrapped), &addresses).unwrap(),
        EventFilterBox::Data(expected)
    );
}
#[test]
fn call_preserves_the_original_trigger_and_authority_and_rejects_corruption() {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (controller, account) = fixture(7, &mut addresses);
    let tag: TriggerId = "scheduled".parse().unwrap();
    let old = RetiredCall {
        trigger_id: Some(tag.clone()),
        authority: Some(controller),
    };
    let result = ExecuteTriggerEventFilter::new()
        .for_trigger(tag)
        .under_authority(account);
    let encoded = text(&old);
    assert_eq!(
        action("by_call_triggers", &encoded, &addresses).unwrap(),
        Some(text(&result))
    );
    assert_eq!(
        manifest(&text(&RetiredBox::ExecuteTrigger(old)), &addresses).unwrap(),
        EventFilterBox::ExecuteTrigger(result)
    );
    let mut corrupted = STANDARD
        .decode(json::from_str::<String>(&encoded).unwrap())
        .unwrap();
    *corrupted.last_mut().unwrap() ^= 1;
    assert_eq!(
        action(
            "by_call_triggers",
            &json::to_json(&STANDARD.encode(corrupted)).unwrap(),
            &addresses
        ),
        Err(865)
    );
}
