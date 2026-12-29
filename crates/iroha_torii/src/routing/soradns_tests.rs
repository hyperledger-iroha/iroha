use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::Signature;
use iroha_data_model::{
    block::BlockHeader,
    events::data::{DataEvent, soradns::SoradnsDirectoryEvent},
    ipfs::IpfsPath,
    soradns::{DIRECTORY_RECORD_VERSION_V1, ResolverDirectoryRecordV1},
};
use nonzero_ext::nonzero;
use std::{str::FromStr, sync::Arc};
fn make_state() -> Arc<State> {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    Arc::new(State::new_for_testing(World::new(), kura, query))
}
fn block_header() -> BlockHeader {
    BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0)
}
fn sample_record() -> ResolverDirectoryRecordV1 {
    let keys = checked_routing_fixture_keypair(
        0x77,
        iroha_crypto::Algorithm::Ed25519,
        "derive SoraDNS directory fixture builder key",
    );
    ResolverDirectoryRecordV1 {
        root_hash: [0x11; 32],
        record_version: DIRECTORY_RECORD_VERSION_V1,
        created_at_ms: 1_111,
        rad_count: 1,
        directory_json_sha256: [0x22; 32],
        previous_root: None,
        published_at_block: 42,
        published_at_unix: 65,
        proof_manifest_cid: IpfsPath::from_str("/ipfs/bafyreiayresolversnapshotaaaaaaaaaaaaaaa")
            .unwrap(),
        builder_public_key: keys.public_key().clone(),
        builder_signature: Signature::try_from_bytes(&[0x42; 64]).unwrap(),
    }
}
#[test]
#[cfg(feature = "app_api")]
fn soradns_directory_latest_returns_not_found_when_empty() {
    use iroha_data_model::{ValidationFail, query::error::QueryExecutionFail};
    let state = make_state();
    let err = handle_v1_soradns_directory_latest(Arc::clone(&state)).unwrap_err();
    match err {
        Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::NotFound)) => {}
        other => panic!("unexpected error variant: {other:?}"),
    }
}
#[test]
#[cfg(feature = "app_api")]
fn soradns_directory_latest_returns_record() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction();
    let record = sample_record();
    {
        let world = tx.world_mut_for_testing();
        world
            .soradns_directory_records_mut_for_testing()
            .insert(record.root_hash, record.clone());
        *world.soradns_directory_latest_mut_for_testing().get_mut() = Some(record.root_hash);
    }
    tx.apply();
    block.commit().unwrap();
    let view = state.view();
    assert_eq!(
        *view.world().soradns_directory_latest(),
        Some(record.root_hash)
    );
    assert!(
        view.world()
            .soradns_directory_records()
            .get(&record.root_hash)
            .is_some()
    );
    drop(view);
    let JsonValueBody(value) = handle_v1_soradns_directory_latest(Arc::clone(&state)).unwrap();
    let Value::Object(map) = value else {
        panic!("expected JSON object for directory payload");
    };
    let expected_hex = hex::encode(record.root_hash);
    assert_eq!(
        map.get("directory_id_hex").and_then(Value::as_str),
        Some(expected_hex.as_str())
    );
    let record_value = map.get("record").cloned().unwrap();
    let decoded: ResolverDirectoryRecordV1 = norito::json::from_value(record_value).unwrap();
    assert_eq!(decoded.root_hash, record.root_hash);
}
#[test]
#[cfg(feature = "app_api")]
fn convert_soradns_event_encodes_payload() {
    use iroha_data_model::soradns::DirectoryRevokedEventV1;
    let event = SoradnsDirectoryEvent::Revoked(DirectoryRevokedEventV1 {
        resolver_id: [0x44; 32],
        reason: RadRevokeReason::GovernanceAction,
        block_height: 99,
    });
    let data = DataEvent::Soradns(event);
    let shared = SharedDataEvent::from(data);
    let value = super::convert_soradns_event(&EventBox::Data(shared)).unwrap();
    let Value::Object(map) = value else {
        panic!("event should be JSON object");
    };
    assert_eq!(map.get("event").and_then(Value::as_str), Some("revoked"));
    let payload = map.get("payload").and_then(Value::as_object).unwrap();
    assert_eq!(
        payload.get("reason").and_then(Value::as_str),
        Some("governance_action")
    );
    let expected_hex = hex::encode([0x44; 32]);
    assert_eq!(
        payload.get("resolver_id_hex").and_then(Value::as_str),
        Some(expected_hex.as_str())
    );
}
