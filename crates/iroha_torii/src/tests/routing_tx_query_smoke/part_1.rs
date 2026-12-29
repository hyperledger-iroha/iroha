use super::*;
use axum::http::StatusCode;
use http_body_util::BodyExt as _;
use iroha_core::{
    block::{BlockBuilder, NewBlock, ValidBlock},
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute as _,
    state::{State, World},
    sumeragi::network_topology::Topology,
    tx::AcceptedTransaction,
};
use iroha_crypto::Algorithm;
use iroha_data_model::prelude as dm;
use iroha_primitives::const_vec::ConstVec;
use std::{borrow::Cow, sync::Arc};
const TEST_ACCOUNT: &str = "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE";
fn checked_smoke_keypair(seed: u8, algorithm: iroha_crypto::Algorithm) -> KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, "transaction query test fixture")
}
fn checked_smoke_account(seed: u8) -> (dm::AccountId, KeyPair) {
    let kp = checked_smoke_keypair(seed, iroha_crypto::Algorithm::Ed25519);
    let account = dm::AccountId::new(kp.public_key().clone());
    (account, kp)
}
fn checked_smoke_account_id(seed: u8) -> AccountId {
    AccountId::new(
        checked_smoke_keypair(seed, iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}
fn account_with_key() -> (dm::AccountId, KeyPair) {
    checked_smoke_account(0x40)
}
#[must_use]
struct DebugEnvGuard {
    prev_torii_debug_match: bool,
    prev_iroha_debug_tx_eval: bool,
}
impl DebugEnvGuard {
    fn enable() -> Self {
        let prev_torii_debug_match = super::debug_toggle_override::set_torii_override(true);
        let prev_iroha_debug_tx_eval = super::debug_toggle_override::set_iroha_override(true);
        Self {
            prev_torii_debug_match,
            prev_iroha_debug_tx_eval,
        }
    }
}
impl Drop for DebugEnvGuard {
    fn drop(&mut self) {
        super::debug_toggle_override::set_torii_override(self.prev_torii_debug_match);
        super::debug_toggle_override::set_iroha_override(self.prev_iroha_debug_tx_eval);
    }
}
fn obj(pairs: Vec<(&'static str, Value)>) -> Value {
    crate::json_object(pairs)
}
fn arr(values: Vec<Value>) -> Value {
    crate::json_array(values)
}
fn val<T: json::JsonSerialize + ?Sized>(value: &T) -> Value {
    crate::json_value(value)
}
fn decode_latin1_utf8(input: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if code > 0xFF {
            return None;
        }
        bytes.push(code as u8);
    }
    String::from_utf8(bytes).ok()
}
fn log_instruction() -> dm::InstructionBox {
    dm::Log::new(dm::Level::INFO, "test".to_string()).into()
}
fn signed_smoke_transaction(
    chain_id: &dm::ChainId,
    authority: &dm::AccountId,
    keypair: &KeyPair,
    creation_time_ms: u64,
    instruction: dm::InstructionBox,
) -> dm::SignedTransaction {
    let mut builder = dm::TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(core::time::Duration::from_millis(creation_time_ms));
    builder
        .with_instructions::<dm::InstructionBox>([instruction])
        .sign(keypair.private_key())
}
fn accepted_smoke_transaction(
    chain_id: &dm::ChainId,
    authority: &dm::AccountId,
    keypair: &KeyPair,
    creation_time_ms: u64,
    instruction: dm::InstructionBox,
) -> AcceptedTransaction<'static> {
    AcceptedTransaction::new_unchecked(Cow::Owned(signed_smoke_transaction(
        chain_id,
        authority,
        keypair,
        creation_time_ms,
        instruction,
    )))
}
fn smoke_state() -> (Arc<State>, Arc<Kura>) {
    let kura = Kura::blank_kura_for_testing();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        LiveQueryStore::start_test(),
    ));
    (state, kura)
}
fn finalize_unmodified_block(state: &Arc<State>, block: NewBlock) {
    let mut state_block = state.block(block.header());
    let valid: ValidBlock = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let committed = valid.clone().commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(state, state_block, committed);
}
fn commit_smoke_transactions(
    state: &Arc<State>,
    leader_seed: u8,
    transactions: Vec<AcceptedTransaction<'static>>,
) {
    let leader = checked_smoke_keypair(leader_seed, iroha_crypto::Algorithm::BlsNormal);
    let _topology = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let block = BlockBuilder::new(transactions)
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    finalize_unmodified_block(state, block);
}

enum SmokeSetupStep {
    IgnoreError(dm::InstructionBox),
    RequireSuccess(dm::InstructionBox),
}

fn commit_smoke_setup(
    state: &Arc<State>,
    leader_seed: u8,
    executor: &dm::AccountId,
    steps: Vec<SmokeSetupStep>,
) {
    let leader = checked_smoke_keypair(leader_seed, iroha_crypto::Algorithm::BlsNormal);
    let _topology = Topology::new(vec![dm::PeerId::new(leader.public_key().clone())]);
    let block = BlockBuilder::new(vec![dummy_accepted_transaction()])
        .chain(0, state.view().latest_block().as_deref())
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let mut transaction = state_block.transaction();
    for step in steps {
        match step {
            SmokeSetupStep::IgnoreError(instruction) => {
                instruction
                    .execute(executor.account(), &mut transaction)
                    .ok();
            }
            SmokeSetupStep::RequireSuccess(instruction) => instruction
                .execute(executor.account(), &mut transaction)
                .expect("smoke setup instruction should succeed"),
        }
    }
    transaction.apply();
    let valid = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let committed = valid.commit_unchecked().unpack(|_| {});
    crate::test_utils::finalize_committed_block(state, state_block, committed);
}

async fn response_value(response: axum::response::Response) -> norito::json::Value {
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    norito::json::from_slice(&body).unwrap()
}
async fn account_transactions_value(
    state: Arc<State>,
    account: String,
    envelope: crate::filter::QueryEnvelope,
) -> norito::json::Value {
    let response = handle_v1_account_transactions(
        state,
        axum::extract::Path(account),
        crate::utils::extractors::NoritoJson(envelope),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    response_value(response).await
}

async fn account_transactions_for_asset(
    state: Arc<State>,
    account: String,
    asset_id: String,
) -> norito::json::Value {
    let response = handle_v1_account_transactions_get(
        state,
        axum::extract::Path(account),
        crate::NoritoQuery(AccountTransactionsGetParams {
            limit: Some(10),
            offset: 0,
            asset_id: Some(asset_id),
            count_mode: Some("exact".to_owned()),
        }),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    response_value(response).await
}

fn transaction_filter_envelope(filter: crate::filter::FilterExpr) -> crate::filter::QueryEnvelope {
    crate::filter::QueryEnvelope {
        filter: Some(filter),
        ..Default::default()
    }
}
#[cfg(feature = "app_api")]
#[test]
fn confidential_relay_decodes_only_versioned_signed_transaction() {
    use iroha_version::codec::EncodeVersioned;
    let (authority, keypair) = account_with_key();
    let chain: dm::ChainId = "test-chain".parse().unwrap();
    let tx = dm::TransactionBuilder::new(
        chain.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<dm::InstructionBox>([log_instruction()])
    .sign(keypair.private_key());
    let versioned = tx.encode_versioned();
    let bare = norito::codec::Encode::encode(&tx);
    let framed = norito::to_bytes(&tx).unwrap();
    let entrypoint = dm::TransactionEntrypoint::External(tx.clone()).encode_versioned();
    let decoded = decode_relay_signed_transaction(&hex::encode(versioned)).unwrap();
    assert_eq!(decoded.chain(), &chain);
    assert_eq!(decoded.authority(), &authority);
    assert!(decode_relay_signed_transaction(&hex::encode(bare)).is_err());
    assert!(decode_relay_signed_transaction(&hex::encode(framed)).is_err());
    assert!(decode_relay_signed_transaction(&hex::encode(entrypoint)).is_err());
    assert!(decode_relay_signed_transaction("0x01").is_err());
}
#[tokio::test]
async fn handle_v1_account_transactions_returns_empty_on_blank_state() {
    let (state, _) = smoke_state();
    let env = crate::filter::QueryEnvelope {
        filter: Some(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("authority".into()),
            norito::json::Value::String(
                "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE".into(),
            ),
        )),
        pagination: crate::filter::Pagination {
            limit: Some(50),
            offset: 0,
        },
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let v = account_transactions_value(
        state,
        "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE".into(),
        env,
    )
    .await;
    let items_len = match &v {
        norito::json::Value::Object(m) => m
            .get("items")
            .and_then(|v| match v {
                norito::json::Value::Array(a) => Some(a.len()),
                _ => None,
            })
            .unwrap_or(0),
        _ => 0,
    };
    let total = match &v {
        norito::json::Value::Object(m) => m
            .get("total")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0),
        _ => 0,
    };
    assert_eq!(items_len, 0);
    assert_eq!(total, 0);
}
#[tokio::test]
async fn handle_v1_transactions_query_returns_empty_on_blank_state() {
    let (state, _) = smoke_state();
    let env = crate::filter::QueryEnvelope {
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Desc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(50),
            offset: 0,
        },
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let resp = handle_v1_transactions_query(
        state,
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    let v = response_value(resp).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert_eq!(v["total"].as_u64(), Some(0));
}
#[tokio::test]
async fn transactions_query_aggregate_uses_sparse_index_for_an_exact_miss() {
    let (state, _) = smoke_state();
    let missing_entrypoint = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"missing-aggregate-entrypoint",
    ))
    .to_string();
    let env = crate::filter::QueryEnvelope {
        query: Some("transaction-aggregate-sparse-miss".to_owned()),
        filter: Some(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("entrypoint_hash".into()),
            norito::json::Value::String(missing_entrypoint),
        )),
        aggregate: Some(crate::filter::AggregateSpec {
            group_by: vec![crate::filter::FieldPath("metadata.readiness_probe".into())],
            metrics: vec![crate::filter::AggregateMetric {
                alias: "occurrences".to_owned(),
                r#fn: crate::filter::AggregateFn::Count,
                field: None,
            }],
            having: None,
        }),
        pagination: crate::filter::Pagination {
            limit: Some(1),
            offset: 0,
        },
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let response = handle_v1_transactions_query(
        state,
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    let value = response_value(response).await;
    assert!(value["items"].as_array().unwrap().is_empty());
    assert_eq!(value["total"].as_u64(), Some(0));
    assert_eq!(value["has_more"].as_bool(), Some(false));
    assert_eq!(value["count_mode"].as_str(), Some("exact"));
    assert_eq!(value["indexed_height"].as_u64(), Some(0));
    assert!(value["indexed_block_hash"].is_null());
    assert_eq!(value["query_source"].as_str(), Some("live"));
}
#[tokio::test]
async fn handle_v1_transactions_visible_query_returns_empty_on_blank_state() {
    let (state, _) = smoke_state();
    let viewer = checked_smoke_account_id(0x41);
    let env = crate::filter::QueryEnvelope {
        query: Some("VisibleTransactions".to_owned()),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Desc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(50),
            offset: 0,
        },
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let resp = handle_v1_transactions_visible_query_with_policy(
        state,
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
        TxHistoryVisibilityScope {
            viewer_account_ids: vec![viewer],
            viewer_dataspace_id: "wonderland".to_owned(),
            allow_dataspace_wide: false,
        },
        None,
    )
    .await
    .unwrap()
    .into_response();
    let v = response_value(resp).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert_eq!(v["total"].as_u64(), Some(0));
}
#[tokio::test]
async fn account_transactions_query_rejects_limit_above_cap() {
    let (state, _) = smoke_state();
    let cap = app_query_limits().max_page_limit;
    let env = crate::filter::QueryEnvelope {
        pagination: crate::filter::Pagination {
            limit: Some(cap + 1),
            offset: 0,
        },
        ..Default::default()
    };
    let err = handle_v1_account_transactions(
        state,
        axum::extract::Path(TEST_ACCOUNT.to_string()),
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await;
    match err {
        Err(Error::AppQueryValidation { code, .. }) => assert_eq!(code, "invalid_pagination"),
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected error for limit above cap"),
    }
}
#[tokio::test]
async fn account_transactions_query_rejects_invalid_field_path() {
    let (state, _) = smoke_state();
    let env = crate::filter::QueryEnvelope {
        filter: Some(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("unsupported.field".into()),
            norito::json::Value::from(1u64),
        )),
        pagination: crate::filter::Pagination {
            limit: Some(1),
            offset: 0,
        },
        ..Default::default()
    };
    let err = handle_v1_account_transactions(
        state,
        axum::extract::Path(TEST_ACCOUNT.to_string()),
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await;
    match err {
        Err(Error::AppQueryValidation { code, .. }) => assert_eq!(code, "invalid_field_path"),
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected error for invalid field"),
    }
}
#[tokio::test]
async fn account_transactions_get_rejects_limit_above_cap() {
    let (state, _) = smoke_state();
    let cap = app_query_limits().max_page_limit;
    let params = AccountTransactionsGetParams {
        limit: Some(cap + 1),
        offset: 0,
        asset_id: None,
        count_mode: None,
    };
    let err = handle_v1_account_transactions_get(
        state,
        axum::extract::Path(TEST_ACCOUNT.to_string()),
        crate::NoritoQuery(params),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await;
    match err {
        Err(Error::AppQueryValidation { code, .. }) => assert_eq!(code, "invalid_pagination"),
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected error for limit above cap"),
    }
}
#[tokio::test]
async fn account_transactions_get_filters_by_asset_id() {
    let (state, _) = smoke_state();
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let (exec_id, _kp_exec) = checked_smoke_account(0x43);
    let (actor_id, kp_actor) = checked_smoke_account(0x44);
    commit_smoke_setup(
        &state,
        0x42,
        &exec_id,
        vec![
            SmokeSetupStep::IgnoreError(
                dm::Register::domain(dm::Domain::new(domain_id.clone())).into(),
            ),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(actor_id.account().clone())).into(),
            ),
        ],
    );
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let asset_def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let asset_id = dm::AssetId::new(asset_def, actor_id.clone().into());
    let mint = dm::Mint::asset_quantity(1_u32, asset_id.clone());
    let signed_asset = signed_smoke_transaction(&chain_id, &actor_id, &kp_actor, 1000, mint.into());
    let entry_hash_asset = format!("{}", signed_asset.hash_as_entrypoint());
    let tx_asset = AcceptedTransaction::new_unchecked(Cow::Owned(signed_asset));
    let tx_log =
        accepted_smoke_transaction(&chain_id, &actor_id, &kp_actor, 1100, log_instruction());
    commit_smoke_transactions(&state, 0x45, vec![tx_asset, tx_log]);
    let params = AccountTransactionsGetParams {
        limit: Some(10),
        offset: 0,
        asset_id: Some(asset_id.to_string()),
        count_mode: Some("exact".to_owned()),
    };
    let actor_literal = actor_id
        .account()
        .to_account_address()
        .and_then(|address| address.to_i105())
        .unwrap();
    let resp = handle_v1_account_transactions_get(
        state,
        axum::extract::Path(actor_literal),
        crate::NoritoQuery(params),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    let parsed = response_value(resp).await;
    let items = parsed["items"].as_array().unwrap();
    assert_eq!(parsed["total"].as_u64(), Some(1));
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["entrypoint_hash"].as_str(),
        Some(entry_hash_asset.as_str())
    );
}
#[tokio::test]
async fn account_transactions_get_includes_recipient_transfer_asset_filters() {
    let (state, _) = smoke_state();
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let (exec_id, _kp_exec) = checked_smoke_account(0x47);
    let (alice_id, kp_alice) = checked_smoke_account(0x48);
    let (bob_id, _kp_bob) = checked_smoke_account(0x49);
    let def_id: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let asset_definition = dm::AssetDefinition::numeric(def_id.clone())
        .with_name(asset_definition_display_name(&def_id));
    commit_smoke_setup(
        &state,
        0x46,
        &exec_id,
        vec![
            SmokeSetupStep::IgnoreError(
                dm::Register::domain(dm::Domain::new(domain_id.clone())).into(),
            ),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(exec_id.account().clone())).into(),
            ),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(alice_id.account().clone())).into(),
            ),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(bob_id.account().clone())).into(),
            ),
            SmokeSetupStep::IgnoreError(dm::Register::asset_definition(asset_definition).into()),
            SmokeSetupStep::IgnoreError(
                dm::Mint::asset_quantity(
                    100_u32,
                    dm::AssetId::new(def_id.clone(), alice_id.account().clone()),
                )
                .into(),
            ),
        ],
    );
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let source_asset_id = dm::AssetId::new(def_id.clone(), alice_id.account().clone());
    let recipient_asset_id = dm::AssetId::new(def_id.clone(), bob_id.account().clone());
    let unrelated_asset_id = dm::AssetId::new(def_id.clone(), exec_id.account().clone());
    let signed_transfer = signed_smoke_transaction(
        &chain_id,
        &alice_id,
        &kp_alice,
        1_000,
        dm::Transfer::asset_quantity(source_asset_id, 7_u32, bob_id.account().clone()).into(),
    );
    let entry_hash = format!("{}", signed_transfer.hash_as_entrypoint());
    let transfer_tx = AcceptedTransaction::new_unchecked(Cow::Owned(signed_transfer));
    commit_smoke_transactions(&state, 0x4A, vec![transfer_tx]);
    let bob_literal = bob_id
        .account()
        .to_account_address()
        .and_then(|address| address.to_i105())
        .unwrap();
    for (asset_id, expected_total) in [
        (def_id.to_string(), 1),
        (recipient_asset_id.to_string(), 1),
        (unrelated_asset_id.to_string(), 0),
    ] {
        let parsed =
            account_transactions_for_asset(state.clone(), bob_literal.clone(), asset_id).await;
        let items = parsed["items"].as_array().unwrap();
        assert_eq!(parsed["total"].as_u64(), Some(expected_total));
        assert_eq!(items.len(), expected_total as usize);
        if expected_total == 1 {
            assert_eq!(
                items[0]["entrypoint_hash"].as_str(),
                Some(entry_hash.as_str())
            );
        }
    }
    let resp = handle_v1_transactions_history_get(
        state,
        crate::NoritoQuery(AccountTransactionsGetParams {
            limit: Some(10),
            offset: 0,
            asset_id: Some(def_id.to_string()),
            count_mode: Some("exact".to_owned()),
        }),
        crate::routing::MaybeTelemetry::for_tests(),
        TxHistoryVisibilityScope {
            viewer_account_ids: vec![bob_id.account().clone()],
            viewer_dataspace_id: domain_id.to_string(),
            allow_dataspace_wide: false,
        },
        None,
    )
    .await
    .unwrap()
    .into_response();
    let parsed = response_value(resp).await;
    let items = parsed["items"].as_array().unwrap();
    assert_eq!(parsed["total"].as_u64(), Some(1));
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["entrypoint_hash"].as_str(),
        Some(entry_hash.as_str())
    );
}
#[tokio::test]
async fn handle_v1_contracts_activity_returns_contract_call_metadata() {
    let (state, _) = smoke_state();
    commit_smoke_transactions(&state, 0x4B, vec![dummy_accepted_transaction()]);
    let (authority, keypair) = account_with_key();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let mut metadata = dm::Metadata::default();
    metadata.insert(
        "contract_address".parse().unwrap(),
        dm::Json::new("tairac1fixturedlmmrouter"),
    );
    metadata.insert(
        "contract_alias".parse().unwrap(),
        dm::Json::new("dlmm_router"),
    );
    metadata.insert(
        "contract_entrypoint".parse().unwrap(),
        dm::Json::new("route_swap"),
    );
    metadata.insert(
        "contract_payload".parse().unwrap(),
        dm::Json::new(norito::json!({
            "amount_in": 100,
            "min_out": 95
        })),
    );
    let gas_asset_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400aa");
    let fee_payment = dm::FeePaymentIntent::sponsor(
        dm::FeeSponsorProgramId::new(authority.clone(), "contract-activity".parse().unwrap()),
        1,
        vec![dm::FeeChargeLimit::new(
            dm::FeeChargeKind::PipelineGas,
            gas_asset_id.clone(),
            dm::Quantity::from(1_000_u32),
        )],
        std::num::NonZeroU64::new(100_000),
    );
    let mut tx_builder = dm::TransactionBuilder::new(chain_id, authority.clone(), fee_payment);
    tx_builder.set_creation_time(core::time::Duration::from_millis(1_710_000_000_000));
    let signed = tx_builder
        .with_metadata(metadata)
        .with_executable(dm::Executable::Instructions(ConstVec::from(Vec::<
            dm::InstructionBox,
        >::new(
        ))))
        .sign(keypair.private_key());
    let entry_hash = format!("{}", signed.hash_as_entrypoint());
    let tx = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
    commit_smoke_transactions(&state, 0x4C, vec![tx]);
    let resp = handle_v1_contracts_activity_get(
        state,
        crate::NoritoQuery(ContractActivityGetParams {
            limit: Some(10),
            offset: 0,
            authority: Some(authority.to_string()),
            contract_alias: Some("dlmm_router".into()),
            contract_entrypoint: Some("route_swap".into()),
            result_ok: Some(true),
            ..Default::default()
        }),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    let parsed = response_value(resp).await;
    let items = parsed["items"].as_array().unwrap();
    assert_eq!(parsed["total"].as_u64(), Some(1));
    assert_eq!(
        items[0]["entrypoint_hash"].as_str(),
        Some(entry_hash.as_str())
    );
    assert_eq!(items[0]["contract_alias"].as_str(), Some("dlmm_router"));
    assert_eq!(items[0]["contract_entrypoint"].as_str(), Some("route_swap"));
    assert_eq!(
        items[0]["contract_payload"]["amount_in"].as_u64(),
        Some(100)
    );
    assert_eq!(items[0]["fee_payment"]["payer"].as_str(), Some("sponsor"));
    assert_eq!(
        items[0]["fee_payment"]["value"]["gas_limit"].as_u64(),
        Some(100_000)
    );
    assert_eq!(
        items[0]["fee_payment"]["value"]["charge_limits"][0]["asset_definition_id"]
            .as_str()
            .unwrap(),
        gas_asset_id.to_string()
    );
}
#[tokio::test]
async fn handle_v1_account_transactions_returns_and_sorts() {
    let (state, _) = smoke_state();
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let (exec_id, _kp_exec) = checked_smoke_account(0x4E);
    let (acc_a, kp_a) = checked_smoke_account(0x4F);
    let account_literal = acc_a.account().to_string();
    commit_smoke_setup(
        &state,
        0x4D,
        &exec_id,
        vec![
            SmokeSetupStep::IgnoreError(dm::Register::domain(dm::Domain::new(domain_id)).into()),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(acc_a.account().clone())).into(),
            ),
        ],
    );
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let tx_a = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let signed_b = signed_smoke_transaction(
        &chain_id,
        &acc_a,
        &kp_a,
        2000,
        dm::Log::new(dm::Level::INFO, "test-b".to_string()).into(),
    );
    let _entry_b_str = format!("{}", signed_b.hash_as_entrypoint());
    let tx_b = AcceptedTransaction::new_unchecked(Cow::Owned(signed_b));
    let signed_c = signed_smoke_transaction(
        &chain_id,
        &acc_a,
        &kp_a,
        2000,
        dm::Log::new(dm::Level::INFO, "test-c".to_string()).into(),
    );
    let _entry_c_str = format!("{}", signed_c.hash_as_entrypoint());
    let tx_c = AcceptedTransaction::new_unchecked(Cow::Owned(signed_c));
    commit_smoke_transactions(&state, 0x50, vec![tx_a, tx_b, tx_c]);
    let timestamp_filter = crate::filter::FilterExpr::Gte(
        crate::filter::FieldPath("timestamp_ms".into()),
        norito::json::Value::from(1000u64),
    );
    let env = crate::filter::QueryEnvelope {
        filter: Some(timestamp_filter.clone()),
        sort: vec![
            crate::filter::SortKey {
                key: crate::filter::FieldPath("timestamp_ms".into()),
                order: crate::filter::Order::Asc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("entrypoint_hash".into()),
                order: crate::filter::Order::Asc,
            },
        ],
        pagination: crate::filter::Pagination {
            limit: Some(2),
            offset: 0,
        },
        ..Default::default()
    };
    let resp = handle_v1_account_transactions(
        state.clone(),
        axum::extract::Path(account_literal.clone()),
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    #[cfg(test)]
    eprintln!("[debug multi_sort] body={}", String::from_utf8_lossy(&body));
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["timestamp_ms"].as_u64(), Some(1000));
    let env2 = crate::filter::QueryEnvelope {
        filter: Some(timestamp_filter),
        sort: vec![
            crate::filter::SortKey {
                key: crate::filter::FieldPath("timestamp_ms".into()),
                order: crate::filter::Order::Asc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("entrypoint_hash".into()),
                order: crate::filter::Order::Asc,
            },
        ],
        pagination: crate::filter::Pagination {
            limit: Some(1),
            offset: 1,
        },
        ..Default::default()
    };
    let v2 = account_transactions_value(state.clone(), account_literal, env2).await;
    let items2 = v2["items"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert_eq!(items2[0]["timestamp_ms"].as_u64(), Some(2000));
    assert_eq!(
        items2[0]["entrypoint_hash"].as_str(),
        items[1]["entrypoint_hash"].as_str()
    );
}
#[tokio::test]
async fn handle_v1_account_transactions_caps_total_with_fetch_size() {
    let (state, _) = smoke_state();
    let (exec_id, _kp_exec) = checked_smoke_account(0x52);
    let (actor_id, kp_actor) = checked_smoke_account(0x53);
    commit_smoke_setup(
        &state,
        0x51,
        &exec_id,
        vec![
            SmokeSetupStep::RequireSuccess(
                dm::Register::account(dm::Account::new(exec_id.account().clone())).into(),
            ),
            SmokeSetupStep::RequireSuccess(
                dm::Register::account(dm::Account::new(actor_id.account().clone())).into(),
            ),
        ],
    );
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let mut accepted = Vec::new();
    for i in 0..5u64 {
        accepted.push(accepted_smoke_transaction(
            &chain_id,
            &actor_id,
            &kp_actor,
            1_000 + i * 250,
            log_instruction(),
        ));
    }
    commit_smoke_transactions(&state, 0x54, accepted);
    let authority_literal = actor_id.account().to_string();
    let env = crate::filter::QueryEnvelope {
        filter: Some(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("authority".into()),
            norito::json::Value::String(authority_literal.clone()),
        )),
        pagination: crate::filter::Pagination {
            limit: Some(2),
            offset: 0,
        },
        fetch_size: Some(2),
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let doc = account_transactions_value(state, authority_literal, env).await;
    assert_eq!(doc["items"].as_array().unwrap().len(), 2);
    assert_eq!(doc["total"].as_u64(), Some(4));
}
#[tokio::test]
async fn multi_sort_and_mixed_eq_ne_filter() {
    let _debug_env = DebugEnvGuard::enable();
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let kp_a = checked_smoke_keypair(0x55, iroha_crypto::Algorithm::Ed25519);
    let kp_b = checked_smoke_keypair(0x56, iroha_crypto::Algorithm::Ed25519);
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let acc_b = dm::AccountId::new(kp_b.public_key().clone());
    let (exec_id, _kp_seed) = checked_smoke_account(0x58);
    commit_smoke_setup(
        &state,
        0x57,
        &exec_id,
        vec![
            SmokeSetupStep::RequireSuccess(
                dm::Register::account(dm::Account::new(exec_id.account().clone())).into(),
            ),
            SmokeSetupStep::RequireSuccess(
                dm::Register::account(dm::Account::new(acc_a.account().clone())).into(),
            ),
            SmokeSetupStep::RequireSuccess(
                dm::Register::account(dm::Account::new(acc_b.account().clone())).into(),
            ),
        ],
    );
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let signed1 = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let entry_hash1_str = format!("{}", signed1.hash_as_entrypoint());
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Owned(signed1));
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_b, &kp_b, 2000, log_instruction());
    commit_smoke_transactions(&state, 0x59, vec![tx1, tx2]);
    let expr = crate::filter::FilterExpr::And(vec![
        crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("result_ok".into()),
            norito::json::Value::Bool(true),
        ),
        crate::filter::FilterExpr::Ne(
            crate::filter::FieldPath("entrypoint_hash".into()),
            norito::json::Value::String(entry_hash1_str),
        ),
        crate::filter::FilterExpr::Gte(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(1500u64),
        ),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![
            crate::filter::SortKey {
                key: crate::filter::FieldPath("result_ok".into()),
                order: crate::filter::Order::Desc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("timestamp_ms".into()),
                order: crate::filter::Order::Asc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("entrypoint_hash".into()),
                order: crate::filter::Order::Asc,
            },
        ],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_b.account().to_string(), env).await;
    let items = v["items"].as_array().unwrap();
    if torii_debug_match_enabled() {
        eprintln!("[torii-debug-response] {:?}", v);
    }
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["timestamp_ms"].as_u64(), Some(2000));
}
#[tokio::test]
async fn handle_v1_account_transactions_emits_requested_format() {
    use iroha_core::{
        block::{BlockBuilder, ValidBlock},
        tx::AcceptedTransaction,
    };
    use iroha_data_model::prelude as dm;
    use std::borrow::Cow;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let (account, kp) = checked_smoke_account(0x5A);
    let tx = accepted_smoke_transaction(&chain_id, &account, &kp, 1000, log_instruction());
    commit_smoke_transactions(&state, 0x5B, vec![tx]);
    let i105_literal = account
        .to_account_address()
        .and_then(|address| address.to_i105())
        .unwrap();
    let env = crate::filter::QueryEnvelope {
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), i105_literal.clone(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let raw = items[0]["authority"].as_str().unwrap();
    let normalized = decode_latin1_utf8(raw).unwrap_or_else(|| raw.to_string());
    assert_eq!(normalized, i105_literal);
}
#[tokio::test]
async fn authority_and_timestamp_bounds_filter_local_and_handler() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x5C, iroha_crypto::Algorithm::Ed25519);
    let kp_b = checked_smoke_keypair(0x5D, iroha_crypto::Algorithm::Ed25519);
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let acc_b = dm::AccountId::new(kp_b.public_key().clone());
    let acc_b_str = acc_b
        .to_account_address()
        .and_then(|address| address.to_i105())
        .unwrap();
    let signed_a = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let _entry_hash_a = format!("{}", signed_a.hash_as_entrypoint());
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Owned(signed_a));
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_b, &kp_b, 2000, log_instruction());
    commit_smoke_transactions(&state, 0x5E, vec![tx1, tx2]);
    let expr = crate::filter::FilterExpr::And(vec![
        crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("authority".into()),
            norito::json::Value::String(acc_b_str.clone()),
        ),
        crate::filter::FilterExpr::Gte(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(1500u64),
        ),
        crate::filter::FilterExpr::Lte(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(2500u64),
        ),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Asc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_b_str.clone(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["timestamp_ms"].as_u64(), Some(2000));
}
#[tokio::test]
async fn or_union_matches_both_authority_or_timestamp() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let (acc_a, kp_a) = checked_smoke_account(0x5F);
    let acc_a_str = acc_a
        .to_account_address()
        .and_then(|address| address.to_i105())
        .unwrap();
    let tx1 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 1500, log_instruction());
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 900, log_instruction());
    commit_smoke_transactions(&state, 0x60, vec![tx1, tx2]);
    let expr = crate::filter::FilterExpr::Or(vec![
        crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("authority".into()),
            norito::json::Value::String(acc_a_str.clone()),
        ),
        crate::filter::FilterExpr::Lt(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(1000u64),
        ),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Asc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_a_str.clone(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let mut stamps: Vec<u64> = items
        .iter()
        .filter_map(|it| it["timestamp_ms"].as_u64())
        .collect();
    stamps.sort_unstable();
    assert_eq!(stamps, vec![900, 1500]);
}
#[tokio::test]
async fn typed_tx_predicate_matches_all_filter() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x61, iroha_crypto::Algorithm::Ed25519);
    let _dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let signed_a = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let _entry_hash_a = format!("{}", signed_a.hash_as_entrypoint());
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Owned(signed_a));
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 2000, log_instruction());
    commit_smoke_transactions(&state, 0x62, vec![tx1, tx2]);
    let expr = crate::filter::FilterExpr::Or(vec![
        crate::filter::FilterExpr::Exists(crate::filter::FieldPath("authority".into())),
        crate::filter::FilterExpr::Lt(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(9_223_372_036_854_775_807u64),
        ),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Asc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(
        state.clone(),
        acc_a
            .account()
            .to_account_address()
            .and_then(|address| address.to_i105())
            .unwrap(),
        env,
    )
    .await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
}
#[tokio::test]
async fn typed_tx_predicate_handles_deep_boolean_and_large_sets() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x63, iroha_crypto::Algorithm::Ed25519);
    let kp_b = checked_smoke_keypair(0x64, iroha_crypto::Algorithm::Ed25519);
    let kp_c = checked_smoke_keypair(0x65, iroha_crypto::Algorithm::Ed25519);
    let _dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let acc_b = dm::AccountId::new(kp_b.public_key().clone());
    let acc_c = dm::AccountId::new(kp_c.public_key().clone());
    let acc_a_str = acc_a.account().to_string();
    let acc_b_str = acc_b.account().to_string();
    let tx1 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_b, &kp_b, 2000, log_instruction());
    let tx3 = accepted_smoke_transaction(
        &chain_id,
        &acc_c,
        &kp_c,
        3000,
        dm::Unregister::domain(DomainId::try_new("bad", "universal").unwrap()).into(),
    );
    let tx4 = accepted_smoke_transaction(
        &chain_id,
        &acc_b,
        &kp_b,
        2500,
        dm::Unregister::domain(DomainId::try_new("nope", "universal").unwrap()).into(),
    );
    commit_smoke_transactions(&state, 0x66, vec![tx1, tx2, tx3, tx4]);
    let mut big_set = vec![
        norito::json::Value::String(acc_a_str.clone()),
        norito::json::Value::String(acc_b_str.clone()),
    ];
    for seed in 0_u8..=u8::MAX {
        if seed == 0x63 || seed == 0x64 {
            continue;
        }
        let (account, _keypair) = checked_smoke_account(seed);
        big_set.push(norito::json::Value::String(account.account().to_string()));
        if big_set.len() == 250 {
            break;
        }
    }
    assert_eq!(big_set.len(), 250);
    let expr = crate::filter::FilterExpr::And(vec![
        crate::filter::FilterExpr::Not(Box::new(crate::filter::FilterExpr::Not(Box::new(
            crate::filter::FilterExpr::In(crate::filter::FieldPath("authority".into()), big_set),
        )))),
        crate::filter::FilterExpr::Or(vec![
            crate::filter::FilterExpr::Gte(
                crate::filter::FieldPath("timestamp_ms".into()),
                json_value(&1500u64),
            ),
            crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("result_ok".into()),
                json_value(&false),
            ),
        ]),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("timestamp_ms".into()),
            order: crate::filter::Order::Asc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_b_str.clone(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let ts: Vec<u64> = items
        .iter()
        .map(|i| i["timestamp_ms"].as_u64().unwrap())
        .collect();
    assert_eq!(ts, vec![2000, 2500]);
}
#[tokio::test]
async fn typed_tx_predicate_handles_authority_equality_sets() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x67, iroha_crypto::Algorithm::Ed25519);
    let kp_b = checked_smoke_keypair(0x68, iroha_crypto::Algorithm::Ed25519);
    let kp_c = checked_smoke_keypair(0x69, iroha_crypto::Algorithm::Ed25519);
    let _dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let acc_b = dm::AccountId::new(kp_b.public_key().clone());
    let acc_c = dm::AccountId::new(kp_c.public_key().clone());
    let acc_a_str = acc_a.account().to_string();
    let acc_b_str = acc_b.account().to_string();
    let acc_c_str = acc_c.account().to_string();
    let tx1 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 1, log_instruction());
    let tx2 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 2, log_instruction());
    let tx3 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 3, log_instruction());
    commit_smoke_transactions(&state, 0x6A, vec![tx1, tx2, tx3]);
    let env_eq = transaction_filter_envelope(crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("authority".into()),
        norito::json::Value::String(acc_a_str.clone()),
    ));
    let v_eq = account_transactions_value(state.clone(), acc_a_str.clone(), env_eq).await;
    assert_eq!(v_eq["items"].as_array().unwrap().len(), 3);
    let env_ne = transaction_filter_envelope(crate::filter::FilterExpr::Ne(
        crate::filter::FieldPath("authority".into()),
        norito::json::Value::String(acc_b_str.clone()),
    ));
    let v_ne = account_transactions_value(state.clone(), acc_a_str.clone(), env_ne).await;
    assert_eq!(v_ne["items"].as_array().unwrap().len(), 3);
    let env_in = transaction_filter_envelope(crate::filter::FilterExpr::In(
        crate::filter::FieldPath("authority".into()),
        vec![
            norito::json::Value::String(acc_a_str.clone()),
            norito::json::Value::String(acc_c_str),
        ],
    ));
    let v_in = account_transactions_value(state.clone(), acc_a_str.clone(), env_in).await;
    assert_eq!(v_in["items"].as_array().unwrap().len(), 3);
    let env_nin = transaction_filter_envelope(crate::filter::FilterExpr::Nin(
        crate::filter::FieldPath("authority".into()),
        vec![norito::json::Value::String(acc_a_str.clone())],
    ));
    let v_nin = account_transactions_value(state.clone(), acc_a_str.clone(), env_nin).await;
    assert_eq!(v_nin["items"].as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn typed_tx_predicate_handles_entrypoint_hash_sets() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x6B, iroha_crypto::Algorithm::Ed25519);
    let _dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let account_literal = acc_a.account().to_string();
    let signed1 = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 10, log_instruction());
    let entry1 = format!("{}", signed1.hash_as_entrypoint());
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Owned(signed1));
    let signed2 = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 20, log_instruction());
    let entry2 = format!("{}", signed2.hash_as_entrypoint());
    let tx2 = AcceptedTransaction::new_unchecked(Cow::Owned(signed2));
    commit_smoke_transactions(&state, 0x6C, vec![tx1, tx2]);
    let env_eq = transaction_filter_envelope(crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("entrypoint_hash".into()),
        norito::json::Value::String(entry1.clone()),
    ));
    let v_eq = account_transactions_value(state.clone(), account_literal.clone(), env_eq).await;
    assert_eq!(v_eq["items"].as_array().unwrap().len(), 1);
    let env_ne = transaction_filter_envelope(crate::filter::FilterExpr::Ne(
        crate::filter::FieldPath("entrypoint_hash".into()),
        norito::json::Value::String(entry1.clone()),
    ));
    let v_ne = account_transactions_value(state.clone(), account_literal.clone(), env_ne).await;
    assert_eq!(v_ne["items"].as_array().unwrap().len(), 1);
    let env_in_one = transaction_filter_envelope(crate::filter::FilterExpr::In(
        crate::filter::FieldPath("entrypoint_hash".into()),
        vec![norito::json::Value::String(entry1.clone())],
    ));
    let v_in_one =
        account_transactions_value(state.clone(), account_literal.clone(), env_in_one).await;
    assert_eq!(v_in_one["items"].as_array().unwrap().len(), 1);
    let env_in_two = transaction_filter_envelope(crate::filter::FilterExpr::In(
        crate::filter::FieldPath("entrypoint_hash".into()),
        vec![
            norito::json::Value::String(entry1.clone()),
            norito::json::Value::String(entry2),
        ],
    ));
    let v_in_two =
        account_transactions_value(state.clone(), account_literal.clone(), env_in_two).await;
    assert_eq!(v_in_two["items"].as_array().unwrap().len(), 2);
    let env_nin = transaction_filter_envelope(crate::filter::FilterExpr::Nin(
        crate::filter::FieldPath("entrypoint_hash".into()),
        vec![norito::json::Value::String(entry1.clone())],
    ));
    let v_nin = account_transactions_value(state.clone(), account_literal, env_nin).await;
    assert_eq!(v_nin["items"].as_array().unwrap().len(), 1);
}
#[tokio::test]
async fn typed_tx_predicate_handles_exists_is_null_entrypoint_and_result() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x6D, iroha_crypto::Algorithm::Ed25519);
    let _dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    let account_literal = acc_a.account().to_string();
    let tx1 = accepted_smoke_transaction(&chain_id, &acc_a, &kp_a, 100, log_instruction());
    let tx2 = accepted_smoke_transaction(
        &chain_id,
        &acc_a,
        &kp_a,
        200,
        dm::Unregister::domain(DomainId::try_new("nope", "universal").unwrap()).into(),
    );
    commit_smoke_transactions(&state, 0x6E, vec![tx1, tx2]);
    let env_exists_entry = transaction_filter_envelope(crate::filter::FilterExpr::Exists(
        crate::filter::FieldPath("entrypoint_hash".into()),
    ));
    let v_exists_entry =
        account_transactions_value(state.clone(), account_literal.clone(), env_exists_entry).await;
    assert_eq!(v_exists_entry["items"].as_array().unwrap().len(), 2);
    let env_null_entry = transaction_filter_envelope(crate::filter::FilterExpr::IsNull(
        crate::filter::FieldPath("entrypoint_hash".into()),
    ));
    let v_null_entry =
        account_transactions_value(state.clone(), account_literal.clone(), env_null_entry).await;
    assert_eq!(v_null_entry["items"].as_array().unwrap().len(), 0);
    let env_exists_result = transaction_filter_envelope(crate::filter::FilterExpr::Exists(
        crate::filter::FieldPath("result_ok".into()),
    ));
    let v_exists_result =
        account_transactions_value(state.clone(), account_literal.clone(), env_exists_result).await;
    assert_eq!(v_exists_result["items"].as_array().unwrap().len(), 2);
    let env_null_result = transaction_filter_envelope(crate::filter::FilterExpr::IsNull(
        crate::filter::FieldPath("result_ok".into()),
    ));
    let v_null_result =
        account_transactions_value(state.clone(), account_literal, env_null_result).await;
    assert_eq!(v_null_result["items"].as_array().unwrap().len(), 0);
}
