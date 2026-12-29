use super::*;
use http_body_util::BodyExt as _;
use iroha_core::{
    block::{BlockBuilder, ValidBlock},
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
    sumeragi::network_topology::Topology,
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{prelude as dm, transaction::signed::TransactionEntrypoint};
use std::{borrow::Cow, num::NonZeroU64, sync::Arc, time::Duration};
fn checked_explorer_lookup_keypair(seed: u8, algorithm: Algorithm) -> KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, "explorer lookup test fixture")
}
fn checked_explorer_lookup_account(seed: u8) -> (dm::AccountId, KeyPair) {
    let keypair = checked_explorer_lookup_keypair(seed, Algorithm::Ed25519);
    let account = dm::AccountId::new(keypair.public_key().clone());
    (account, keypair)
}
#[derive(
    crate::json_macros::JsonDeserialize, norito::derive::NoritoDeserialize, Debug, Default, Clone,
)]
struct ExplorerInstructionsEndpointQuery {
    account: Option<String>,
    page: Option<u64>,
    per_page: Option<u64>,
}

async fn explorer_instructions_for_account(
    state: Arc<State>,
    account: &dm::AccountId,
) -> norito::json::Value {
    use axum::{Router, routing::get};
    use tower::ServiceExt as _;

    let app = Router::new().route(
        ENDPOINT_EXPLORER_INSTRUCTIONS,
        get(
            move |crate::NoritoQuery(query): crate::NoritoQuery<
                ExplorerInstructionsEndpointQuery,
            >| {
                let state = Arc::clone(&state);
                async move {
                    let account = query.account.map(|raw| {
                        dm::AccountId::parse_encoded(&raw)
                            .unwrap()
                            .into_account_id()
                    });
                    handle_v1_explorer_instructions(
                        state,
                        MaybeTelemetry::disabled(),
                        crate::explorer::ExplorerPaginationQuery {
                            page: query.page.unwrap_or(0),
                            per_page: query.per_page.unwrap_or(20),
                        },
                        ExplorerInstructionQuery {
                            account,
                            authority: None,
                            transaction_hash: None,
                            status: None,
                            block: None,
                            kind: None,
                            asset_id: None,
                        },
                    )
                    .await
                }
            },
        ),
    );
    let response = app
        .oneshot(
            http::Request::builder()
                .method("GET")
                .uri(format!(
                    "{ENDPOINT_EXPLORER_INSTRUCTIONS}?account={}&page=0&per_page=10",
                    urlencoding::encode(&account.to_string())
                ))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), http::StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    norito::json::from_slice(&body).unwrap()
}
fn build_state_with_transactions(
    instruction_batches: Vec<Vec<dm::InstructionBox>>,
) -> (Arc<State>, Vec<HashOf<TransactionEntrypoint>>) {
    build_state_with_executables(
        instruction_batches
            .into_iter()
            .map(dm::Executable::from)
            .collect(),
    )
}
fn build_state_with_executables(
    executables: Vec<dm::Executable>,
) -> (Arc<State>, Vec<HashOf<TransactionEntrypoint>>) {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        query,
    ));
    let chain: dm::ChainId = "test-chain".parse().unwrap();
    let (authority, authority_key) = checked_explorer_lookup_account(0x20);
    let mut hashes = Vec::new();
    let mut txs = Vec::new();
    for (index, executable) in executables.into_iter().enumerate() {
        let gas_limit = executable
            .requires_transaction_gas_limit()
            .then(|| NonZeroU64::new(10_000).unwrap());
        let mut builder = dm::TransactionBuilder::new(
            chain.clone(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), gas_limit),
        );
        builder.set_creation_time(Duration::from_millis(1_710_000_000_000 + index as u64));
        let signed = builder
            .with_executable(executable)
            .sign(authority_key.private_key());
        hashes.push(signed.hash_as_entrypoint());
        txs.push(AcceptedTransaction::new_unchecked(Cow::Owned(signed)));
    }
    let leader = checked_explorer_lookup_keypair(0x21, Algorithm::BlsNormal);
    let _topology = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let unverified = BlockBuilder::new(txs)
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(unverified.header());
    let valid: ValidBlock = unverified
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let committed = valid.commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(&state, state_block, committed);
    (state, hashes)
}
fn build_state_with_single_transaction(
    instructions: Vec<dm::InstructionBox>,
) -> (Arc<State>, HashOf<TransactionEntrypoint>) {
    let (state, mut hashes) = build_state_with_transactions(vec![instructions]);
    let target_hash = hashes.remove(0);
    (state, target_hash)
}
fn build_state_with_unindexed_kura_transaction(
    instructions: Vec<dm::InstructionBox>,
) -> (Arc<State>, HashOf<TransactionEntrypoint>) {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        query,
    ));
    let chain: dm::ChainId = "test-chain".parse().unwrap();
    let (authority, authority_key) = checked_explorer_lookup_account(0x22);
    let mut builder = dm::TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1_710_000_000_000));
    let signed = builder
        .with_instructions(instructions)
        .sign(authority_key.private_key());
    let target_hash = signed.hash_as_entrypoint();
    let tx = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
    let leader = checked_explorer_lookup_keypair(0x23, Algorithm::BlsNormal);
    let _topology = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let unverified = BlockBuilder::new(vec![tx])
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(unverified.header());
    let valid: ValidBlock = unverified
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    drop(state_block);
    let committed = valid.commit_unchecked().unpack(|_| {});
    let signed_block: iroha_data_model::block::SignedBlock = committed.into();
    kura.store_block(Arc::new(signed_block)).unwrap();
    (state, target_hash)
}
#[test]
fn explorer_instruction_history_collects_requested_page_only() {
    let instructions = vec![
        dm::Log::new(dm::Level::INFO, "first".to_owned()).into(),
        dm::Log::new(dm::Level::INFO, "second".to_owned()).into(),
        dm::Log::new(dm::Level::INFO, "third".to_owned()).into(),
    ];
    let (state, target_hash) = build_state_with_single_transaction(instructions);
    let filters = ExplorerInstructionFilters::default();
    let (items, pagination) = collect_instruction_history(
        state.as_ref(),
        state.committed_height() as u64,
        &filters,
        2,
        2,
    )
    .unwrap();
    assert_eq!(pagination.total_items, 3);
    assert_eq!(pagination.total_pages, 2);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].index, 2);
    assert_eq!(items[0].transaction_hash, target_hash.to_string());
}
#[test]
fn explorer_instruction_reads_include_batch_items_in_order() {
    let first: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "first batch item".to_owned()).into();
    let second: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "second batch item".to_owned()).into();
    let executable = dm::Executable::Batch(
        vec![
            dm::ExecutableBatchItem::from(first),
            dm::ExecutableBatchItem::from(second),
        ]
        .into(),
    );
    let (state, mut hashes) = build_state_with_executables(vec![executable]);
    let target_hash = hashes.remove(0);
    let filters = ExplorerInstructionFilters::default();
    let max_height = state.committed_height() as u64;
    let (items, pagination) =
        collect_instruction_history(state.as_ref(), max_height, &filters, 1, 10).unwrap();
    assert_eq!(pagination.total_items, 2);
    assert_eq!(
        items.iter().map(|item| item.index).collect::<Vec<_>>(),
        vec![0, 1]
    );
    let latest =
        collect_latest_instruction_history(state.as_ref(), max_height, &filters, 10).unwrap();
    assert_eq!(
        latest.iter().map(|item| item.index).collect::<Vec<_>>(),
        vec![0, 1]
    );
    let detail =
        find_instruction_detail(state.as_ref(), max_height, target_hash.to_string(), 1).unwrap();
    assert_eq!(detail.index, 1);
}
#[test]
fn explorer_instruction_history_transaction_hash_index_miss_returns_empty_page() {
    let instructions = vec![dm::Log::new(dm::Level::INFO, "indexed-miss".to_owned()).into()];
    let (state, target_hash) = build_state_with_unindexed_kura_transaction(instructions);
    let filters = ExplorerInstructionFilters {
        transaction_hash: Some(target_hash),
        ..ExplorerInstructionFilters::default()
    };
    let (items, pagination) =
        collect_instruction_history(state.as_ref(), 1, &filters, 1, 10).unwrap();
    assert!(items.is_empty());
    assert_eq!(pagination.total_items, 0);
    assert_eq!(pagination.total_pages, 0);
}
#[test]
fn explorer_latest_transactions_respect_limit() {
    let (state, hashes) = build_state_with_transactions(vec![
        vec![dm::Log::new(dm::Level::INFO, "first".to_owned()).into()],
        vec![dm::Log::new(dm::Level::INFO, "second".to_owned()).into()],
        vec![dm::Log::new(dm::Level::INFO, "third".to_owned()).into()],
    ]);
    let filters = ExplorerTransactionFilters::default();
    let items = collect_latest_transaction_summaries(
        state.as_ref(),
        state.committed_height() as u64,
        &filters,
        2,
    )
    .unwrap();
    assert_eq!(items.len(), 2);
    let expected: std::collections::BTreeSet<String> =
        hashes.into_iter().map(|hash| hash.to_string()).collect();
    let actual: Vec<String> = items.into_iter().map(|item| item.hash).collect();
    for hash in actual {
        assert!(expected.contains(&hash));
    }
}
#[test]
fn explorer_latest_instruction_history_respects_limit() {
    let instructions = vec![
        dm::Log::new(dm::Level::INFO, "first".to_owned()).into(),
        dm::Log::new(dm::Level::INFO, "second".to_owned()).into(),
        dm::Log::new(dm::Level::INFO, "third".to_owned()).into(),
    ];
    let (state, target_hash) = build_state_with_single_transaction(instructions);
    let filters = ExplorerInstructionFilters::default();
    let items = collect_latest_instruction_history(
        state.as_ref(),
        state.committed_height() as u64,
        &filters,
        2,
    )
    .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].index, 0);
    assert_eq!(items[1].index, 1);
    assert_eq!(items[0].transaction_hash, target_hash.to_string());
    assert_eq!(items[1].transaction_hash, target_hash.to_string());
}
#[test]
fn explorer_latest_instruction_history_transaction_hash_index_miss_returns_empty() {
    let instructions = vec![dm::Log::new(dm::Level::INFO, "latest-indexed-miss".to_owned()).into()];
    let (state, target_hash) = build_state_with_unindexed_kura_transaction(instructions);
    let filters = ExplorerInstructionFilters {
        transaction_hash: Some(target_hash),
        ..ExplorerInstructionFilters::default()
    };
    let items = collect_latest_instruction_history(state.as_ref(), 1, &filters, 10).unwrap();
    assert!(items.is_empty());
}
#[tokio::test]
async fn explorer_instructions_endpoint_account_filter_includes_mint_and_burn() {
    let (alice, _) = checked_explorer_lookup_account(0x24);
    let (bob, _) = checked_explorer_lookup_account(0x25);
    let def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400bb");
    let alice_asset = dm::AssetId::new(def.clone(), alice.clone());
    let bob_asset = dm::AssetId::new(def, bob.clone());
    let instructions = vec![
        dm::Mint::asset_quantity(10_u32, alice_asset.clone()).into(),
        dm::Burn::asset_quantity(1_u32, alice_asset).into(),
        dm::Mint::asset_quantity(10_u32, bob_asset.clone()).into(),
        dm::Burn::asset_quantity(1_u32, bob_asset).into(),
    ];
    let (state, tx_hash) = build_state_with_single_transaction(instructions);
    let payload = explorer_instructions_for_account(state, &alice).await;
    let items = payload["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let expected_hash = tx_hash.to_string();
    for item in items {
        assert_eq!(
            item["transaction_hash"].as_str(),
            Some(expected_hash.as_str())
        );
    }
    let mut indexes: Vec<u64> = items
        .iter()
        .filter_map(|item| item["index"].as_u64())
        .collect();
    indexes.sort_unstable();
    assert_eq!(indexes, vec![0, 1]);
    let mut kinds: Vec<String> = items
        .iter()
        .filter_map(|item| item["kind"].as_str().map(ToOwned::to_owned))
        .collect();
    kinds.sort();
    assert_eq!(kinds, vec!["Burn".to_owned(), "Mint".to_owned()]);
}
#[tokio::test]
async fn explorer_instructions_endpoint_account_filter_includes_multisig_custom_propose() {
    use iroha_executor_data_model::isi::multisig::MultisigPropose;
    let (multisig, _) = checked_explorer_lookup_account(0x26);
    let custom: dm::InstructionBox =
        MultisigPropose::new(multisig.clone(), Vec::new(), None).into();
    let (state, tx_hash) = build_state_with_single_transaction(vec![custom]);
    let payload = explorer_instructions_for_account(state, &multisig).await;
    let items = payload["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["transaction_hash"].as_str(),
        Some(tx_hash.to_string().as_str())
    );
    assert_eq!(items[0]["kind"].as_str(), Some("Custom"));
}
#[test]
fn explorer_detail_lookup_returns_transaction_and_instruction() {
    let instructions = vec![
        dm::Log::new(dm::Level::INFO, "first".to_owned()).into(),
        dm::Log::new(dm::Level::INFO, "second".to_owned()).into(),
    ];
    let (state, target_hash) = build_state_with_single_transaction(instructions);
    let max_height = state.committed_height() as u64;
    let tx = find_transaction_detail(state.as_ref(), max_height, target_hash.to_string()).unwrap();
    assert_eq!(tx.hash, target_hash.to_string());
    let instruction =
        find_instruction_detail(state.as_ref(), max_height, target_hash.to_string(), 1).unwrap();
    assert_eq!(instruction.index, 1);
    let missing = find_instruction_detail(state.as_ref(), max_height, target_hash.to_string(), 42);
    assert!(missing.is_err());
}
