use super::*;
use axum::http::StatusCode;
use http_body_util::BodyExt;
use iroha_core::{
    block::{BlockBuilder, ValidBlock},
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute as _,
    state::{State, World},
    sumeragi::network_topology::Topology,
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::prelude as dm;
use std::{borrow::Cow, sync::Arc};
fn checked_econometrics_keypair(seed: u8, algorithm: Algorithm) -> KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, "asset econometrics test fixture")
}
#[tokio::test]
async fn explorer_asset_definition_econometrics_aggregates_velocity_and_issuance() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        query,
    ));
    let leader0 = checked_econometrics_keypair(0xD0, Algorithm::BlsNormal);
    let _topo0 = Topology::new(vec![dm::PeerId::new(leader0.public_key().clone())]);
    let unverified0 = BlockBuilder::new(vec![dummy_accepted_transaction()])
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader0.private_key())
        .unpack(|_| {});
    let mut st_block0 = state.block(unverified0.header());
    let mut stx0 = st_block0.transaction();
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let kp_exec = checked_econometrics_keypair(0xD1, Algorithm::Ed25519);
    let exec_id = dm::AccountId::new(kp_exec.public_key().clone());
    let kp_alice = checked_econometrics_keypair(0xD2, Algorithm::Ed25519);
    let alice_id = dm::AccountId::new(kp_alice.public_key().clone());
    let kp_bob = checked_econometrics_keypair(0xD3, Algorithm::Ed25519);
    let bob_id = dm::AccountId::new(kp_bob.public_key().clone());
    let kp_carol = checked_econometrics_keypair(0xD4, Algorithm::Ed25519);
    let carol_id = dm::AccountId::new(kp_carol.public_key().clone());
    let def_id: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    dm::Register::domain(dm::Domain::new(domain_id.clone()))
        .execute(exec_id.account(), &mut stx0)
        .ok();
    dm::Register::account(dm::Account::new(exec_id.account().clone()))
        .execute(exec_id.account(), &mut stx0)
        .ok();
    dm::Register::account(dm::Account::new(alice_id.account().clone()))
        .execute(exec_id.account(), &mut stx0)
        .ok();
    dm::Register::account(dm::Account::new(bob_id.account().clone()))
        .execute(exec_id.account(), &mut stx0)
        .ok();
    dm::Register::account(dm::Account::new(carol_id.account().clone()))
        .execute(exec_id.account(), &mut stx0)
        .ok();
    dm::Register::asset_definition({
        let __asset_definition_id = def_id.clone();
        dm::AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(asset_definition_display_name(&__asset_definition_id))
    })
    .execute(exec_id.account(), &mut stx0)
    .ok();
    dm::Mint::asset_quantity(
        1_000_u32,
        dm::AssetId::new(def_id.clone(), alice_id.clone().into()),
    )
    .execute(exec_id.account(), &mut stx0)
    .ok();
    dm::Mint::asset_quantity(
        10_u32,
        dm::AssetId::new(def_id.clone(), bob_id.clone().into()),
    )
    .execute(exec_id.account(), &mut stx0)
    .ok();
    stx0.apply();
    let valid0 = unverified0
        .clone()
        .validate_and_record_transactions(&mut st_block0)
        .unpack(|_| {});
    let committed0 = valid0.commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(&state, st_block0, committed0);
    let now_ms: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let asset_alice = dm::AssetId::new(def_id.clone(), alice_id.clone().into());
    let asset_bob = dm::AssetId::new(def_id.clone(), bob_id.clone().into());
    let mint_ms = now_ms.saturating_sub(50 * 60 * 1000);
    let mut txb_mint = dm::TransactionBuilder::new(
        chain_id.clone(),
        exec_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    txb_mint.set_creation_time(core::time::Duration::from_millis(mint_ms));
    let signed_mint = txb_mint
        .with_instructions::<dm::InstructionBox>([dm::Mint::asset_quantity(
            100_u32,
            asset_alice.clone(),
        )
        .into()])
        .sign(kp_exec.private_key());
    let tx_mint = AcceptedTransaction::new_unchecked(Cow::Owned(signed_mint));
    let transfer_ms = now_ms.saturating_sub(2 * 60 * 60 * 1000);
    let mut txb_transfer = dm::TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    txb_transfer.set_creation_time(core::time::Duration::from_millis(transfer_ms));
    let signed_transfer = txb_transfer
        .with_instructions::<dm::InstructionBox>([dm::Transfer::asset_quantity(
            asset_alice.clone(),
            7_u32,
            bob_id.clone().into(),
        )
        .into()])
        .sign(kp_alice.private_key());
    let tx_transfer = AcceptedTransaction::new_unchecked(Cow::Owned(signed_transfer));
    let batch_ms = now_ms.saturating_sub(30 * 60 * 1000);
    let entry_a = dm::TransferAssetBatchEntry::new(
        alice_id.clone().into(),
        bob_id.clone().into(),
        def_id.clone(),
        1_u32,
    );
    let entry_b = dm::TransferAssetBatchEntry::new(
        alice_id.clone().into(),
        carol_id.clone().into(),
        def_id.clone(),
        2_u32,
    );
    let batch = dm::TransferAssetBatch::new(vec![entry_a, entry_b]);
    let mut txb_batch = dm::TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    txb_batch.set_creation_time(core::time::Duration::from_millis(batch_ms));
    let signed_batch = txb_batch
        .with_instructions::<dm::InstructionBox>([batch.into()])
        .sign(kp_alice.private_key());
    let tx_batch = AcceptedTransaction::new_unchecked(Cow::Owned(signed_batch));
    let burn_ms = now_ms.saturating_sub(10 * 24 * 60 * 60 * 1000);
    let mut txb_burn = dm::TransactionBuilder::new(
        chain_id,
        bob_id.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    txb_burn.set_creation_time(core::time::Duration::from_millis(burn_ms));
    let signed_burn = txb_burn
        .with_instructions::<dm::InstructionBox>([dm::Burn::asset_quantity(
            5_u32,
            asset_bob.clone(),
        )
        .into()])
        .sign(kp_bob.private_key());
    let tx_burn = AcceptedTransaction::new_unchecked(Cow::Owned(signed_burn));
    let leader = checked_econometrics_keypair(0xD5, Algorithm::BlsNormal);
    let _topo = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let unverified = BlockBuilder::new(vec![tx_mint, tx_transfer, tx_batch, tx_burn])
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut st_block = state.block(unverified.header());
    let valid: ValidBlock = unverified
        .validate_and_record_transactions(&mut st_block)
        .unpack(|_| {});
    let committed = valid.commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(&state, st_block, committed);
    let resp = handle_v1_explorer_asset_definition_econometrics(state, def_id)
        .await
        .unwrap()
        .into_response();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let doc: norito::json::Value = norito::json::from_slice(body.as_ref()).unwrap();
    let velocity = doc
        .get("velocity_windows")
        .and_then(norito::json::Value::as_array)
        .unwrap();
    let win1h = velocity
        .iter()
        .find(|entry| entry.get("key").and_then(norito::json::Value::as_str) == Some("1h"))
        .unwrap();
    let win24h = velocity
        .iter()
        .find(|entry| entry.get("key").and_then(norito::json::Value::as_str) == Some("24h"))
        .unwrap();
    assert_eq!(
        win1h.get("transfers").and_then(norito::json::Value::as_u64),
        Some(2)
    );
    assert_eq!(
        win24h
            .get("transfers")
            .and_then(norito::json::Value::as_u64),
        Some(3)
    );
    assert_eq!(
        win1h
            .get("unique_senders")
            .and_then(norito::json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        win1h
            .get("unique_receivers")
            .and_then(norito::json::Value::as_u64),
        Some(2)
    );
    assert_eq!(
        win1h.get("amount").and_then(norito::json::Value::as_str),
        Some("3")
    );
    assert_eq!(
        win24h.get("amount").and_then(norito::json::Value::as_str),
        Some("10")
    );
    let issuance = doc
        .get("issuance_windows")
        .and_then(norito::json::Value::as_array)
        .unwrap();
    let iss1h = issuance
        .iter()
        .find(|entry| entry.get("key").and_then(norito::json::Value::as_str) == Some("1h"))
        .unwrap();
    let iss7d = issuance
        .iter()
        .find(|entry| entry.get("key").and_then(norito::json::Value::as_str) == Some("7d"))
        .unwrap();
    assert_eq!(
        iss1h
            .get("mint_count")
            .and_then(norito::json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        iss1h
            .get("burn_count")
            .and_then(norito::json::Value::as_u64),
        Some(0)
    );
    assert_eq!(
        iss1h.get("minted").and_then(norito::json::Value::as_str),
        Some("100")
    );
    assert_eq!(
        iss1h.get("burned").and_then(norito::json::Value::as_str),
        Some("0")
    );
    assert_eq!(
        iss1h.get("net").and_then(norito::json::Value::as_str),
        Some("100")
    );
    assert_eq!(
        iss7d
            .get("burn_count")
            .and_then(norito::json::Value::as_u64),
        Some(0)
    );
    let series = doc
        .get("issuance_series")
        .and_then(norito::json::Value::as_array)
        .unwrap();
    assert_eq!(series.len(), 30);
    let sum_series = |field: &str| -> i128 {
        series
            .iter()
            .map(|entry| {
                entry
                    .get(field)
                    .and_then(norito::json::Value::as_str)
                    .unwrap_or("0")
                    .parse::<i128>()
                    .unwrap_or(0)
            })
            .sum()
    };
    assert_eq!(sum_series("minted"), 100);
    assert_eq!(sum_series("burned"), 5);
}
