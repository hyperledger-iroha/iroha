use super::*;
use iroha_data_model::account::AccountId;
use iroha_test_samples::{ALICE_ID, BOB_ID};
#[test]
fn projections_emit_i105_authority_when_requested() {
    let account: AccountId = ALICE_ID.clone();
    let i105 = account
        .to_account_address()
        .and_then(|addr| addr.to_i105())
        .unwrap();
    let expected = i105;
    let projection = TxProjection {
        authority: Some(account.to_string()),
        timestamp_ms: Some(123),
        entrypoint_hash: "deadbeef".into(),
        entrypoint_kind: "unknown".into(),
        result_ok: true,
        memo: None,
    };
    let items = tx_projections_to_json(&[projection]);
    let authority = items[0]
        .get("authority")
        .and_then(norito::json::Value::as_str)
        .unwrap();
    assert_eq!(authority, expected);
}
#[test]
fn projections_preserve_i105_literals_by_default() {
    let account: AccountId = BOB_ID.clone();
    let projection = TxProjection {
        authority: Some(account.to_string()),
        timestamp_ms: None,
        entrypoint_hash: "cafebabe".into(),
        entrypoint_kind: "unknown".into(),
        result_ok: false,
        memo: None,
    };
    let items = tx_projections_to_json(&[projection]);
    let authority = items[0]
        .get("authority")
        .and_then(norito::json::Value::as_str)
        .unwrap();
    assert_eq!(authority, account.to_string());
}
#[test]
fn projections_emit_memo_when_present() {
    let projection = TxProjection {
        authority: None,
        timestamp_ms: Some(123),
        entrypoint_hash: "feedbabe".into(),
        entrypoint_kind: "unknown".into(),
        result_ok: true,
        memo: Some("QR invoice 42".to_owned()),
    };
    let items = tx_projections_to_json(&[projection]);
    assert_eq!(items[0]["memo"].as_str(), Some("QR invoice 42"));
}
#[test]
fn trader_module_alias_candidates_are_parseable_contract_aliases() {
    for module in TRADER_MODULE_ORDER {
        for alias in trader_module_alias_candidates(module) {
            alias
                .parse::<iroha_data_model::smart_contract::ContractAlias>()
                .unwrap_or_else(|err| panic!("invalid alias candidate `{alias}`: {err}"));
        }
    }
}
#[test]
fn projections_omit_invalid_authority_literals() {
    let projection = TxProjection {
        authority: Some("operator1@banka".to_string()),
        timestamp_ms: Some(123),
        entrypoint_hash: "deadbeef".into(),
        entrypoint_kind: "unknown".into(),
        result_ok: true,
        memo: None,
    };
    let items = tx_projections_to_json(&[projection]);
    assert!(items[0].get("authority").is_none());
}
#[test]
fn contract_activity_projection_json_preserves_payload_and_fee_fields() {
    let account: AccountId = ALICE_ID.clone();
    let projection = ContractActivityProjection {
        authority: Some(account.to_string()),
        timestamp_ms: Some(456),
        entrypoint_hash: "feedface".into(),
        result_ok: true,
        contract_address: "tairac1router".into(),
        contract_alias: Some("dlmm_router".into()),
        contract_entrypoint: Some("route_swap".into()),
        contract_payload: Some(norito::json!({
            "amount_in": 10,
            "min_out": 9
        })),
        fee_payment: Some(iroha_data_model::transaction::FeePaymentIntent::sponsor(
            iroha_data_model::nexus::FeeSponsorProgramId::new(
                account.clone(),
                "projection".parse().unwrap(),
            ),
            1,
            Vec::new(),
            std::num::NonZeroU64::new(100_000),
        )),
    };
    let items = contract_activity_projections_to_json(&[projection]);
    assert_eq!(items[0]["contract_entrypoint"].as_str(), Some("route_swap"));
    assert_eq!(items[0]["fee_payment"]["payer"].as_str(), Some("sponsor"));
    assert_eq!(
        items[0]["fee_payment"]["value"]["gas_limit"].as_u64(),
        Some(100_000)
    );
    assert_eq!(items[0]["contract_payload"]["amount_in"].as_u64(), Some(10));
    assert!(items[0].get("fee_sponsor").is_none());
}

fn indexed_contract_activity(
    id: u64,
    authority: &AccountId,
    result_ok: bool,
    contract_address: &str,
    contract_alias: &str,
    contract_entrypoint: &str,
) -> ContractActivityProjection {
    ContractActivityProjection {
        authority: Some(authority.to_string()),
        timestamp_ms: Some(id * 100),
        entrypoint_hash: format!("hash-{id}"),
        result_ok,
        contract_address: contract_address.into(),
        contract_alias: Some(contract_alias.into()),
        contract_entrypoint: Some(contract_entrypoint.into()),
        ..Default::default()
    }
}

fn sample_contract_activity_index() -> ContractActivityIndex {
    let alice: AccountId = ALICE_ID.clone();
    let bob: AccountId = BOB_ID.clone();
    let items = vec![
        indexed_contract_activity(1, &alice, true, "router-a", "dlmm_router", "route_swap"),
        indexed_contract_activity(2, &alice, false, "router-a", "dlmm_router", "cancel_swap"),
        indexed_contract_activity(3, &bob, true, "router-b", "other_router", "route_swap"),
        indexed_contract_activity(4, &alice, true, "router-a", "dlmm_router", "route_swap"),
    ];
    let mut index = ContractActivityIndex::default();
    for projection in items {
        append_contract_activity_projection(&mut index, projection);
    }
    index
}
#[test]
fn contract_activity_index_prefers_smallest_exact_match_set() {
    let index = sample_contract_activity_index();
    let params = ContractActivityGetParams {
        authority: Some(ALICE_ID.to_string()),
        contract_address: Some("router-a".into()),
        contract_alias: Some("dlmm_router".into()),
        contract_entrypoint: Some("cancel_swap".into()),
        result_ok: Some(false),
        ..Default::default()
    };
    match contract_activity_candidate_positions(&index, &params) {
        ContractCandidatePositions::Indexed(positions) => {
            assert_eq!(positions.as_ref(), &[1]);
        }
        other => panic!("expected indexed candidate set, got {other:?}"),
    }
}
#[test]
fn contract_activity_index_intersects_exact_match_sets() {
    let index = sample_contract_activity_index();
    let params = ContractActivityGetParams {
        authority: Some(ALICE_ID.to_string()),
        contract_entrypoint: Some("route_swap".into()),
        result_ok: Some(true),
        ..Default::default()
    };
    match contract_activity_candidate_positions(&index, &params) {
        ContractCandidatePositions::Indexed(positions) => {
            assert_eq!(positions.as_ref(), &[0, 3]);
        }
        other => panic!("expected indexed candidate set, got {other:?}"),
    }
}
#[test]
fn contract_activity_indexed_pager_respects_filters_and_offset() {
    let index = sample_contract_activity_index();
    let params = ContractActivityGetParams {
        authority: Some(ALICE_ID.to_string()),
        contract_address: Some("router-a".into()),
        contract_alias: Some("dlmm_router".into()),
        contract_entrypoint: Some("route_swap".into()),
        result_ok: Some(true),
        ..Default::default()
    };
    let (items, total) = collect_contract_activity_page(
        &index,
        &params,
        EffectivePagination {
            limit: Some(1),
            offset: 1,
            cap: 100,
        },
        None,
    );
    assert_eq!(total, 2);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].entrypoint_hash, "hash-1");
}
#[test]
fn contract_event_projection_json_preserves_generic_fields() {
    let account: AccountId = ALICE_ID.clone();
    let projection = ContractEventProjection {
        event_id: "feedface:0".into(),
        schema_version: 1,
        provenance: "derived".into(),
        authority: Some(account.to_string()),
        timestamp_ms: Some(456),
        tx_hash_hex: "feedface".into(),
        block_height: 9,
        block_hash_hex: "block-feedface".into(),
        result_ok: true,
        contract_address: "tairac1router".into(),
        contract_alias: Some("dlmm_router".into()),
        module: "dlmm_router".into(),
        event_kind: "route_swap".into(),
        participants: vec![account.to_string()],
        asset_ids: vec!["xor#universal".into()],
        numeric_fields: norito::json!({ "amount_in": 10 })
            .as_object()
            .cloned()
            .unwrap(),
        payload: Some(norito::json!({
            "amount_in": 10,
            "min_out": 9
        })),
        fee_payment: Some(iroha_data_model::transaction::FeePaymentIntent::sponsor(
            iroha_data_model::nexus::FeeSponsorProgramId::new(
                account.clone(),
                "projection".parse().unwrap(),
            ),
            1,
            Vec::new(),
            std::num::NonZeroU64::new(100_000),
        )),
    };
    let items = contract_event_projections_to_json(&[projection]);
    assert_eq!(items[0]["event_kind"].as_str(), Some("route_swap"));
    assert_eq!(items[0]["block_height"].as_u64(), Some(9));
    assert_eq!(items[0]["numeric_fields"]["amount_in"].as_u64(), Some(10));
    assert_eq!(items[0]["asset_ids"][0].as_str(), Some("xor#universal"));
    assert_eq!(items[0]["fee_payment"]["payer"].as_str(), Some("sponsor"));
}

fn indexed_contract_event(
    id: u64,
    authority: &AccountId,
    result_ok: bool,
    contract_address: &str,
    contract_alias: &str,
    module: &str,
    event_kind: &str,
    participants: Vec<String>,
    asset_ids: Vec<String>,
) -> ContractEventProjection {
    ContractEventProjection {
        event_id: format!("hash-{id}:0"),
        schema_version: 1,
        provenance: "derived".into(),
        authority: Some(authority.to_string()),
        timestamp_ms: Some(id * 100),
        tx_hash_hex: format!("hash-{id}"),
        block_height: id,
        block_hash_hex: format!("block-{id}"),
        result_ok,
        contract_address: contract_address.into(),
        contract_alias: Some(contract_alias.into()),
        module: module.into(),
        event_kind: event_kind.into(),
        participants,
        asset_ids,
        ..Default::default()
    }
}

fn sample_contract_event_index() -> ContractEventIndex {
    let alice: AccountId = ALICE_ID.clone();
    let bob: AccountId = BOB_ID.clone();
    let items = vec![
        indexed_contract_event(
            1,
            &alice,
            true,
            "router-a",
            "dlmm_router",
            "swaps",
            "route_swap",
            vec![alice.to_string()],
            vec!["xor#universal".into()],
        ),
        indexed_contract_event(
            2,
            &alice,
            false,
            "router-a",
            "dlmm_router",
            "swaps",
            "cancel_swap",
            vec![alice.to_string()],
            vec!["xor#universal".into()],
        ),
        indexed_contract_event(
            3,
            &bob,
            true,
            "router-b",
            "other_router",
            "perps",
            "open_position",
            vec![bob.to_string(), alice.to_string()],
            vec!["usdt#soraswap.universal".into()],
        ),
        indexed_contract_event(
            4,
            &alice,
            true,
            "router-a",
            "dlmm_router",
            "swaps",
            "route_swap",
            vec![alice.to_string(), "i105sponsor@universal".into()],
            vec!["xor#universal".into(), "usdt#soraswap.universal".into()],
        ),
    ];
    let mut index = ContractEventIndex::default();
    for projection in items {
        append_contract_event_projection(&mut index, projection);
    }
    index
}
#[test]
fn contract_event_index_intersects_exact_match_sets() {
    let index = sample_contract_event_index();
    let params = ContractEventGetParams {
        authority: Some(ALICE_ID.to_string()),
        module: Some("swaps".into()),
        event_kind: Some("route_swap".into()),
        asset_id: Some("xor#universal".into()),
        provenance: Some("derived".into()),
        result_ok: Some(true),
        ..Default::default()
    };
    match contract_event_candidate_positions(&index, &params) {
        ContractCandidatePositions::Indexed(positions) => {
            assert_eq!(positions.as_ref(), &[0, 3]);
        }
        other => panic!("expected indexed candidate set, got {other:?}"),
    }
}
#[test]
fn contract_event_indexed_pager_respects_participant_filter_and_offset() {
    let index = sample_contract_event_index();
    let params = ContractEventGetParams {
        participant: Some(ALICE_ID.to_string()),
        result_ok: Some(true),
        ..Default::default()
    };
    let (items, total) = collect_contract_event_page(
        &index,
        &params,
        EffectivePagination {
            limit: Some(1),
            offset: 1,
            cap: 100,
        },
        None,
    );
    assert_eq!(total, 3);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].tx_hash_hex, "hash-3");
}
#[test]
fn uranai_event_payload_normalization_redacts_private_proofs() {
    assert_eq!(
        canonical_contract_module(Some("uranai::markets.universal"), "tairac1uranai"),
        Some("uranai")
    );
    assert_eq!(
        canonical_contract_event_kind("uranai", "private_buy"),
        Some("private_shares_bought")
    );
    let payload = IrohaJson::new(norito::json!({
        "market_id": "mkt-1",
        "outcome_index": 1,
        "collateral_in": 25,
        "proof_env": "secret-proof",
        "proof": "secret-proof-alias",
        "proofs": [
            {
                "proofEnv": "nested-secret",
                "note": "kept"
            }
        ],
        "open_verify": {
            "openVerifyProof": "nested-open-secret",
            "publicSignal": "kept"
        },
        "wallet": {
            "private_key": "nested-private-key"
        }
    }));
    let normalized =
        canonical_contract_event_payload("uranai", "private_buy", Some(&payload)).unwrap();
    let value = json::parse_value(normalized.get()).unwrap();
    assert_eq!(value["market_id"].as_str(), Some("mkt-1"));
    assert_eq!(value["private_proof_redacted"].as_bool(), Some(true));
    assert!(value.get("proof_env").is_none());
    assert!(value.get("proof").is_none());
    assert!(value["proofs"][0].get("proofEnv").is_none());
    assert_eq!(value["proofs"][0]["note"].as_str(), Some("kept"));
    assert!(value["open_verify"].get("openVerifyProof").is_none());
    assert_eq!(value["open_verify"]["publicSignal"].as_str(), Some("kept"));
    assert!(value["wallet"].get("private_key").is_none());
}
fn uranai_projection(
    event_kind: &str,
    block_height: u64,
    timestamp_ms: u64,
    payload: Value,
) -> ContractEventProjection {
    ContractEventProjection {
        event_id: format!("uranai-{block_height}:0"),
        schema_version: 1,
        provenance: "emitted".into(),
        authority: Some(ALICE_ID.to_string()),
        timestamp_ms: Some(timestamp_ms),
        tx_hash_hex: format!("hash-{block_height}"),
        block_height,
        block_hash_hex: format!("block-{block_height}"),
        result_ok: true,
        contract_address: "tairac1uranai".into(),
        contract_alias: Some("uranai::markets.universal".into()),
        module: "uranai".into(),
        event_kind: event_kind.into(),
        participants: vec![ALICE_ID.to_string()],
        asset_ids: Vec::new(),
        numeric_fields: Map::new(),
        payload: Some(payload),
        fee_payment: None,
    }
}
fn sample_uranai_history_index() -> ContractEventIndex {
    let mut index = ContractEventIndex::default();
    for projection in [
        uranai_projection(
            "market_created",
            1,
            100,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_count": 2,
                "spec_json": {
                    "outcomeCount": 2,
                    "outcomes": [
                        { "id": "yes", "label": "Yes" },
                        { "id": "no", "label": "No" }
                    ]
                }
            }),
        ),
        uranai_projection(
            "shares_bought",
            2,
            200,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 0,
                "collateral_in": 100
            }),
        ),
        uranai_projection(
            "private_shares_bought",
            3,
            300,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 1,
                "collateral_in": 80,
                "private_proof_redacted": true
            }),
        ),
        uranai_projection(
            "shares_sold",
            4,
            400,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 0,
                "shares_in": 5
            }),
        ),
    ] {
        append_contract_event_projection(&mut index, projection);
    }
    index
}

fn uranai_history_json(
    index: &ContractEventIndex,
    limit: u64,
    offset: u64,
    contract_alias: Option<&str>,
    since_timestamp_ms: Option<u64>,
    until_timestamp_ms: Option<u64>,
) -> Value {
    let params = UranaiMarketHistoryParams {
        market_id: "mkt-1".into(),
        limit: Some(limit),
        offset,
        contract_address: None,
        contract_alias: contract_alias.map(Into::into),
        since_timestamp_ms,
        until_timestamp_ms,
        count_mode: Some("exact".into()),
    };
    uranai_market_history_rollup_to_json_value(
        index,
        &params,
        EffectivePagination {
            limit: Some(limit),
            offset,
            cap: 100,
        },
        AppCountMode::Exact,
    )
}

#[test]
fn uranai_market_history_rollup_replays_before_range_and_paginates() {
    let index = sample_uranai_history_index();
    let json = uranai_history_json(
        &index,
        1,
        0,
        Some("uranai::markets.universal"),
        Some(250),
        Some(450),
    );
    assert_eq!(json["ok"].as_bool(), Some(true));
    assert_eq!(json["marketId"].as_str(), Some("mkt-1"));
    assert_eq!(json["incompleteReplay"].as_bool(), Some(false));
    assert_eq!(json["total"].as_u64(), Some(2));
    assert_eq!(json["next_offset"].as_u64(), Some(1));
    assert_eq!(json["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(json["items"][0]["side"].as_str(), Some("private_buy"));
    assert_eq!(json["items"][0]["tradeCount"].as_u64(), Some(2));
    assert_eq!(json["items"][0]["volumeXorTotal"].as_u64(), Some(180));
    assert_eq!(
        json["items"][0]["outcomes"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(
        json["items"][0]["outcomes"][1]["label"].as_str(),
        Some("No")
    );
}
#[test]
fn uranai_market_history_rollup_replays_in_block_order() {
    let mut index = ContractEventIndex::default();
    for projection in [
        uranai_projection(
            "private_shares_bought",
            3,
            300,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 1,
                "collateral_in": 80
            }),
        ),
        uranai_projection(
            "shares_bought",
            2,
            200,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 0,
                "collateral_in": 100
            }),
        ),
        uranai_projection(
            "market_created",
            1,
            100,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_count": 2
            }),
        ),
    ] {
        append_contract_event_projection(&mut index, projection);
    }
    let json = uranai_history_json(&index, 10, 0, None, None, None);
    assert_eq!(json["incompleteReplay"].as_bool(), Some(false));
    assert_eq!(json["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(json["items"][0]["side"].as_str(), Some("buy"));
    assert_eq!(json["items"][0]["tradeCount"].as_u64(), Some(1));
    assert_eq!(json["items"][1]["side"].as_str(), Some("private_buy"));
    assert_eq!(json["items"][1]["tradeCount"].as_u64(), Some(2));
    assert_eq!(json["items"][1]["volumeXorTotal"].as_u64(), Some(180));
}
#[test]
fn uranai_market_history_rollup_marks_mismatched_replay_incomplete() {
    let mut index = ContractEventIndex::default();
    append_contract_event_projection(
        &mut index,
        uranai_projection(
            "market_created",
            1,
            100,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_count": 2
            }),
        ),
    );
    append_contract_event_projection(
        &mut index,
        uranai_projection(
            "shares_sold",
            2,
            200,
            norito::json!({
                "market_id": "mkt-1",
                "outcome_index": 0,
                "shares_in": 5
            }),
        ),
    );
    let json = uranai_history_json(&index, 10, 0, None, None, None);
    assert_eq!(json["incompleteReplay"].as_bool(), Some(true));
    assert!(json["warning"].as_str().is_some());
    assert_eq!(json["items"].as_array().map(Vec::len), Some(0));
}
#[test]
fn uranai_market_history_rollup_warns_on_unreplayable_metadata() {
    let mut index = sample_uranai_history_index();
    let mut missing_payload = uranai_projection(
        "shares_bought",
        5,
        500,
        norito::json!({
            "market_id": "mkt-1",
            "outcome_index": 1,
            "collateral_in": 70
        }),
    );
    missing_payload.payload = None;
    append_contract_event_projection(&mut index, missing_payload);
    append_contract_event_projection(
        &mut index,
        uranai_projection(
            "shares_bought",
            6,
            600,
            norito::json!({
                "outcome_index": 1,
                "collateral_in": 90
            }),
        ),
    );
    append_contract_event_projection(
        &mut index,
        uranai_projection(
            "shares_bought",
            7,
            700,
            norito::json!({
                "market_id": "mkt-other",
                "outcome_index": 1,
                "collateral_in": 1000000
            }),
        ),
    );
    let json = uranai_history_json(&index, 10, 0, None, None, None);
    assert_eq!(json["incompleteReplay"].as_bool(), Some(true));
    assert!(json["warning"].as_str().is_some());
    assert_eq!(json["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(json["items"][2]["side"].as_str(), Some("sell"));
    assert_eq!(json["items"][2]["volumeXorTotal"].as_u64(), Some(183));
}
fn sample_swap_fill_rollup() -> SwapFillRollup {
    SwapFillRollup {
        authority: ALICE_ID.to_string(),
        contract_address: "tairac1router".into(),
        contract_alias: Some("dlmm_router::dlmm.universal".into()),
        base_asset_id: "xor#universal".into(),
        quote_asset_id: "usdt#soraswap.universal".into(),
        history_head: 7,
        scanned: 2,
        total: 2,
        items: vec![
            SwapFillRollupItem {
                record_id: 7,
                trader: ALICE_ID.to_string(),
                input_is_base: 0,
                amount_in: 40,
                amount_out: 60,
                min_out: 55,
                side: "sell".into(),
                price: 1.5,
                protection_ratio: Some(1.2),
                timestamp_ms: Some(2_000),
                execution_hash: Some("hash-sell".into()),
            },
            SwapFillRollupItem {
                record_id: 6,
                trader: ALICE_ID.to_string(),
                input_is_base: 1,
                amount_in: 50,
                amount_out: 100,
                min_out: 95,
                side: "buy".into(),
                price: 0.5,
                protection_ratio: Some(1.1),
                timestamp_ms: Some(1_000),
                execution_hash: Some("hash-buy".into()),
            },
        ],
    }
}
#[test]
fn swap_fill_rollup_json_respects_limit_and_offset() {
    let rollup = sample_swap_fill_rollup();
    let json = swap_fill_rollup_to_json_value(&rollup, Some(1), 1);
    assert_eq!(json["ok"].as_bool(), Some(true));
    assert_eq!(json["authority"].as_str(), Some(rollup.authority.as_str()));
    assert_eq!(json["history_head"].as_u64(), Some(7));
    assert_eq!(json["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(json["items"][0]["recordId"].as_u64(), Some(6));
    assert_eq!(json["items"][0]["executionHash"].as_str(), Some("hash-buy"));
}
#[test]
fn compute_swap_analytics_tracks_realized_and_open_inventory() {
    let rollup = sample_swap_fill_rollup();
    let analytics = compute_swap_analytics(&rollup.items);
    assert_eq!(analytics.avg_entry, Some(0.5));
    assert_eq!(analytics.avg_exit, Some(1.5));
    assert_eq!(analytics.open_quote_amount, 60.0);
    assert_eq!(analytics.realized_pnl_base, 40.0);
    assert_eq!(analytics.unrealized_pnl_base, Some(60.0));
    assert_eq!(analytics.total_pnl_base, Some(100.0));
    assert_eq!(analytics.win_rate, Some(1.0));
    let avg_cushion_ratio = analytics.avg_cushion_ratio.unwrap();
    assert!((avg_cushion_ratio - 1.15).abs() < 1e-9);
}
#[test]
fn trader_activity_page_ignores_unsupported_modules() {
    let mut index = sample_contract_event_index();
    append_contract_event_projection(
        &mut index,
        indexed_contract_event(
            5,
            &ALICE_ID,
            true,
            "router-c",
            "unknown_router",
            "unsupported",
            "custom_event",
            vec![ALICE_ID.to_string()],
            Vec::new(),
        ),
    );
    let params = ContractEventGetParams {
        authority: Some(ALICE_ID.to_string()),
        result_ok: Some(true),
        ..Default::default()
    };
    let (items, total) = collect_trader_activity_page(
        &index,
        &params,
        EffectivePagination {
            limit: Some(1),
            offset: 0,
            cap: 100,
        },
    );
    assert_eq!(total, 2);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].tx_hash_hex, "hash-4");
}
