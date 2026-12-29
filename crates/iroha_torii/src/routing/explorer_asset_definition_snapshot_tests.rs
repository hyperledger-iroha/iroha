use super::*;
use axum::http::StatusCode;
use http_body_util::BodyExt;
use iroha_core::{
    block::BlockBuilder,
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute as _,
    state::{State, World},
    sumeragi::network_topology::Topology,
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::prelude as dm;
use std::sync::Arc;
fn checked_snapshot_keypair(seed: u8, algorithm: Algorithm) -> KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, "asset snapshot test fixture")
}

async fn snapshot_document(alice_balance: u32, bob_balance: u32) -> norito::json::Value {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        query,
    ));
    let leader = checked_snapshot_keypair(0xE0, Algorithm::BlsNormal);
    let _topology = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let unverified = BlockBuilder::new(vec![dummy_accepted_transaction()])
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(unverified.header());
    let mut state_tx = state_block.transaction();
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let executor = dm::AccountId::new(
        checked_snapshot_keypair(0xE1, Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let alice = dm::AccountId::new(
        checked_snapshot_keypair(0xE2, Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let bob = dm::AccountId::new(
        checked_snapshot_keypair(0xE3, Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let definition_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    dm::Register::domain(dm::Domain::new(domain_id))
        .execute(executor.account(), &mut state_tx)
        .ok();
    for account in [&executor, &alice, &bob] {
        dm::Register::account(dm::Account::new(account.account().clone()))
            .execute(executor.account(), &mut state_tx)
            .ok();
    }
    dm::Register::asset_definition(
        dm::AssetDefinition::numeric(definition_id.clone())
            .with_name(asset_definition_display_name(&definition_id)),
    )
    .execute(executor.account(), &mut state_tx)
    .ok();
    for (account, balance) in [(&alice, alice_balance), (&bob, bob_balance)] {
        dm::Mint::asset_quantity(
            balance,
            dm::AssetId::new(definition_id.clone(), account.clone().into()),
        )
        .execute(executor.account(), &mut state_tx)
        .ok();
    }
    state_tx.apply();
    let valid = unverified
        .clone()
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let committed = valid.commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(&state, state_block, committed);

    let response = handle_v1_explorer_asset_definition_snapshot(state, definition_id)
        .await
        .unwrap()
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    norito::json::from_slice(body.as_ref()).unwrap()
}

#[tokio::test]
async fn explorer_asset_definition_snapshot_computes_distribution_metrics() {
    let doc = snapshot_document(100, 100).await;
    assert_eq!(
        doc.get("holders_total")
            .and_then(norito::json::Value::as_u64),
        Some(2)
    );
    assert_eq!(
        doc.get("total_supply")
            .and_then(norito::json::Value::as_str),
        Some("200")
    );
    let distribution = doc
        .get("distribution")
        .and_then(norito::json::Value::as_object)
        .unwrap();
    let parse_f64 = |field: &str| -> f64 {
        distribution
            .get(field)
            .and_then(norito::json::Value::as_f64)
            .expect(field)
    };
    let parse_u64 = |field: &str| -> u64 {
        distribution
            .get(field)
            .and_then(norito::json::Value::as_u64)
            .expect(field)
    };
    assert!(parse_f64("gini").abs() < 1e-9);
    assert!((parse_f64("hhi") - 0.5).abs() < 1e-9);
    assert!(parse_f64("theil").abs() < 1e-9);
    assert!((parse_f64("entropy") - std::f64::consts::LN_2).abs() < 1e-6);
    assert!((parse_f64("entropy_normalized") - 1.0).abs() < 1e-9);
    assert_eq!(parse_u64("nakamoto_33"), 1);
    assert_eq!(parse_u64("nakamoto_51"), 2);
    assert_eq!(parse_u64("nakamoto_67"), 2);
    assert!((parse_f64("top1") - 0.5).abs() < 1e-9);
    assert!((parse_f64("top5") - 1.0).abs() < 1e-9);
    assert_eq!(
        distribution
            .get("median")
            .and_then(norito::json::Value::as_str),
        Some("100")
    );
    assert_eq!(
        distribution
            .get("p90")
            .and_then(norito::json::Value::as_str),
        Some("100")
    );
    assert_eq!(
        distribution
            .get("p99")
            .and_then(norito::json::Value::as_str),
        Some("100")
    );
    let lorenz = distribution
        .get("lorenz")
        .and_then(norito::json::Value::as_array)
        .unwrap();
    let first = lorenz
        .first()
        .and_then(norito::json::Value::as_object)
        .unwrap();
    let last = lorenz
        .last()
        .and_then(norito::json::Value::as_object)
        .unwrap();
    let parse_point = |point: &norito::json::Map, field: &str| -> f64 {
        point
            .get(field)
            .and_then(norito::json::Value::as_f64)
            .expect(field)
    };
    assert!(parse_point(first, "population").abs() < 1e-9);
    assert!(parse_point(first, "share").abs() < 1e-9);
    assert!((parse_point(last, "population") - 1.0).abs() < 1e-9);
    assert!((parse_point(last, "share") - 1.0).abs() < 1e-9);
    let top_holders = doc
        .get("top_holders")
        .and_then(norito::json::Value::as_array)
        .unwrap();
    assert_eq!(top_holders.len(), 2);
}
#[tokio::test]
async fn explorer_asset_definition_snapshot_quantiles_use_nearest_rank() {
    let doc = snapshot_document(1, 100).await;
    assert_eq!(
        doc.get("holders_total")
            .and_then(norito::json::Value::as_u64),
        Some(2)
    );
    assert_eq!(
        doc.get("total_supply")
            .and_then(norito::json::Value::as_str),
        Some("101")
    );
    let distribution = doc
        .get("distribution")
        .and_then(norito::json::Value::as_object)
        .unwrap();
    assert_eq!(
        distribution
            .get("p90")
            .and_then(norito::json::Value::as_str),
        Some("100")
    );
    assert_eq!(
        distribution
            .get("p99")
            .and_then(norito::json::Value::as_str),
        Some("100")
    );
    let parse_u64 = |field: &str| -> u64 {
        distribution
            .get(field)
            .and_then(norito::json::Value::as_u64)
            .expect(field)
    };
    assert_eq!(parse_u64("nakamoto_33"), 1);
    assert_eq!(parse_u64("nakamoto_51"), 1);
    assert_eq!(parse_u64("nakamoto_67"), 1);
}
