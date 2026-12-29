use super::*;
use axum::http::{HeaderValue, StatusCode, header::CONTENT_TYPE};
use http_body_util::BodyExt as _;
use iroha_primitives::json::Json;
use nonzero_ext::nonzero;
use std::str::FromStr;
fn selector_state() -> (std::sync::Arc<iroha_core::state::State>, AssetDefinitionId) {
    let authority = AccountId::new(
        super::checked_routing_fixture_keypair(
            0xe6,
            iroha_crypto::Algorithm::Ed25519,
            "derive zk roots selector fixture authority key",
        )
        .public_key()
        .clone(),
    );
    let domain_id: DomainId = DomainId::try_new("issuer", "universal").unwrap();
    let definition_id = AssetDefinitionId::new(domain_id.clone(), Name::from_str("usd").unwrap());
    let definition = AssetDefinition::numeric(definition_id.clone())
        .with_name("usd".to_owned())
        .build(&authority);
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let state = std::sync::Arc::new(iroha_core::state::State::new_for_testing(
        iroha_core::state::World::with([domain], [account], [definition]),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    ));
    bind_permanent_asset_alias_for_test(&state, &authority, &definition_id, "usd#main");
    seed_zk_asset_frontier_for_test(
        &state,
        &definition_id,
        Vec::new(),
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        None,
    );
    (state, definition_id)
}
fn seed_zk_asset_frontier_for_test(
    state: &std::sync::Arc<iroha_core::state::State>,
    definition_id: &AssetDefinitionId,
    commitments: Vec<[u8; 32]>,
    circuit_id: &str,
    root_override: Option<[u8; 32]>,
) -> [u8; 32] {
    let root = iroha_core::zk::confidential_v2::compute_confidential_root_v2(&commitments).unwrap();
    let vk_id = iroha_data_model::proof::VerifyingKeyId::new("halo2/ipa", "torii_transfer_v2_test");
    let mut vk_record = iroha_data_model::proof::VerifyingKeyRecord::new_with_owner(
        1,
        circuit_id,
        None,
        "test",
        iroha_data_model::zk::BackendTag::Halo2IpaPasta,
        "pallas",
        [0x42; 32],
        [0x43; 32],
    );
    vk_record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    let next_height =
        core::num::NonZeroU64::new((state.committed_height() as u64).saturating_add(1).max(1))
            .unwrap();
    let header = iroha_data_model::block::BlockHeader::new(next_height, None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut tx = block.transaction();
    {
        let world = tx.world_mut_for_testing();
        world
            .verifying_keys_mut_for_testing()
            .insert(vk_id.clone(), vk_record);
        let mut zk_state = iroha_core::state::ZkAssetState::default();
        zk_state.commitments = commitments;
        zk_state.root_history = match root_override {
            Some(root) => vec![root],
            None if zk_state.commitments.is_empty() => Vec::new(),
            None => vec![root],
        };
        zk_state.vk_transfer = Some(iroha_core::state::ZkAssetVerifierBinding {
            id: vk_id,
            commitment: [0x43; 32],
        });
        world
            .zk_assets_mut_for_testing()
            .insert(definition_id.clone(), zk_state);
    }
    tx.apply();
    block.commit().unwrap();
    root
}
fn assert_query_conversion_contains(err: Error, expected: &str) {
    assert!(matches!(
        err,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message)
        )) if message.contains(expected)
    ));
}
fn assert_empty_anchored_roots(payload: &ZkRootsGetResponseDto) {
    assert_eq!(payload.latest, "");
    assert!(payload.roots.is_empty());
    assert!(payload.evaluated_block_height > 0);
    assert_eq!(payload.evaluated_block_hash.len(), 64);
    assert!(
        payload
            .evaluated_block_hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
}
#[derive(Clone, Copy)]
enum AssetDefinitionSelectorCase {
    Alias,
    TrimmedAlias,
    Base58,
    Blank,
    Prefixed,
    UnknownAlias,
    UnknownBase58,
}
fn assert_asset_definition_selector(case: AssetDefinitionSelectorCase) {
    let (state, definition_id) = selector_state();
    let view = state.world_view();
    let selector = match case {
        AssetDefinitionSelectorCase::Alias => "usd#main".to_owned(),
        AssetDefinitionSelectorCase::TrimmedAlias => "  usd#main  ".to_owned(),
        AssetDefinitionSelectorCase::Base58 => definition_id.to_string(),
        AssetDefinitionSelectorCase::Blank => "   ".to_owned(),
        AssetDefinitionSelectorCase::Prefixed => {
            "prefix:550e8400e29b11d4a7164466554400dd".to_owned()
        }
        AssetDefinitionSelectorCase::UnknownAlias => "usd#missing".to_owned(),
        AssetDefinitionSelectorCase::UnknownBase58 => {
            test_asset_definition_literal_from_hex("550e8400e29b41d4a7164466554400ef")
        }
    };
    let result = resolve_asset_definition_selector(&view, &selector, 0);
    match case {
        AssetDefinitionSelectorCase::Alias
        | AssetDefinitionSelectorCase::TrimmedAlias
        | AssetDefinitionSelectorCase::Base58 => assert_eq!(result.unwrap(), definition_id),
        AssetDefinitionSelectorCase::Blank => assert!(matches!(
            result.unwrap_err(),
            Error::Query(iroha_data_model::ValidationFail::NotPermitted(ref message))
                if message.contains("invalid asset selector")
        )),
        AssetDefinitionSelectorCase::Prefixed => assert!(matches!(
            result.unwrap_err(),
            Error::Query(iroha_data_model::ValidationFail::NotPermitted(_))
        )),
        AssetDefinitionSelectorCase::UnknownAlias | AssetDefinitionSelectorCase::UnknownBase58 => {
            assert!(matches!(
                result.unwrap_err(),
                Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                    iroha_data_model::query::error::QueryExecutionFail::NotFound
                ))
            ))
        }
    }
}
#[test]
fn resolve_asset_definition_selector_covers_canonical_and_rejected_literals() {
    for case in [
        AssetDefinitionSelectorCase::Alias,
        AssetDefinitionSelectorCase::TrimmedAlias,
        AssetDefinitionSelectorCase::Base58,
        AssetDefinitionSelectorCase::Blank,
        AssetDefinitionSelectorCase::Prefixed,
        AssetDefinitionSelectorCase::UnknownAlias,
        AssetDefinitionSelectorCase::UnknownBase58,
    ] {
        assert_asset_definition_selector(case);
    }
}
#[test]
fn parse_tx_history_asset_selector_accepts_asset_alias_literal() {
    let parsed = parse_tx_history_asset_selector("usd#main").unwrap();
    match parsed {
        TxHistoryAssetSelectorInput::DefinitionSelector(value) => {
            assert_eq!(value, "usd#main")
        }
        other => panic!("unexpected selector variant: {other:?}"),
    }
}
#[test]
fn resolve_tx_history_asset_selector_accepts_asset_alias_literal() {
    let (state, definition_id) = selector_state();
    let view = state.world_view();
    let resolved = resolve_tx_history_asset_selector(&view, 0, Some("usd#main"), None).unwrap();
    assert!(matches!(
        resolved,
        Some(TxHistoryAssetSelector::DefinitionId(ref id)) if id == &definition_id
    ));
}
#[test]
fn resolve_tx_history_asset_selector_rejects_alias_outside_allowed_definition() {
    let (state, definition_id) = selector_state();
    let view = state.world_view();
    let other_definition = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400ee");
    let err =
        resolve_tx_history_asset_selector(&view, 0, Some("usd#main"), Some(&other_definition))
            .unwrap_err();
    assert!(matches!(
        err,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message)
        )) if message
            == "asset_id is outside the allowed transaction history asset definition"
    ));
    assert_ne!(definition_id, other_definition);
}
#[test]
fn typed_fee_payment_validation_rejects_missing_contract_gas() {
    let intent = iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None);
    assert!(validate_app_api_fee_payment(&intent, false).is_ok());
    assert!(validate_app_api_fee_payment(&intent, true).is_err());
}
#[test]
fn multisig_propose_metadata_forwards_only_non_fee_metadata() {
    let policy_hash = "ABCDEFabcdef0123456789abcdef0123456789abcdef0123456789abcdef0000";
    let validation_fee_policy_metadata = normalize_validation_fee_policy_metadata(
        Some("7".to_owned()),
        Some(policy_hash.to_owned()),
        Some("1".to_owned()),
        Some("2".to_owned()),
    )
    .unwrap();
    let metadata = build_multisig_propose_metadata_with_validation_fee(
        Some("memo"),
        validation_fee_policy_metadata.as_ref().map(
            |(version, hash, instruction_index, transfer_entry_index)| {
                (
                    *version,
                    hash.as_str(),
                    *instruction_index,
                    *transfer_entry_index,
                )
            },
        ),
    );
    let gas_asset_id = metadata
        .get("gas_asset_id")
        .cloned()
        .and_then(|value| value.try_into_any_norito::<String>().ok());
    let policy_version = metadata
        .get(iroha_data_model::validation_fee::VALIDATION_FEE_POLICY_VERSION_METADATA_KEY)
        .cloned()
        .and_then(|value| value.try_into_any_norito::<u64>().ok());
    let policy_hash = metadata
        .get(iroha_data_model::validation_fee::VALIDATION_FEE_POLICY_HASH_METADATA_KEY)
        .cloned()
        .and_then(|value| value.try_into_any_norito::<String>().ok());
    let instruction_index = metadata
        .get(iroha_data_model::validation_fee::VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY)
        .cloned()
        .and_then(|value| value.try_into_any_norito::<u64>().ok());
    let transfer_entry_index = metadata
        .get(iroha_data_model::validation_fee::VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY)
        .cloned()
        .and_then(|value| value.try_into_any_norito::<u64>().ok());
    assert_eq!(gas_asset_id, None);
    assert!(metadata.get("fee_sponsor").is_none());
    assert!(metadata.get("gas_limit").is_none());
    assert_eq!(policy_version, Some(7));
    assert_eq!(instruction_index, Some(1));
    assert_eq!(transfer_entry_index, Some(2));
    assert_eq!(
        policy_hash.as_deref(),
        Some("abcdefabcdef0123456789abcdef0123456789abcdef0123456789abcdef0000")
    );
}
#[test]
fn normalize_validation_fee_policy_metadata_requires_complete_well_formed_pair() {
    assert!(
        normalize_validation_fee_policy_metadata(None, None, None, None)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        normalize_validation_fee_policy_metadata(
            Some(" 7 ".to_owned()),
            Some("ABCDEFabcdef0123456789abcdef0123456789abcdef0123456789abcdef0000".to_owned(),),
            Some(" 1 ".to_owned()),
            Some(" 2 ".to_owned()),
        )
        .unwrap()
        .as_ref()
        .map(|(version, hash, instruction_index, transfer_entry_index)| {
            (
                *version,
                hash.as_str(),
                *instruction_index,
                *transfer_entry_index,
            )
        }),
        Some((
            7,
            "abcdefabcdef0123456789abcdef0123456789abcdef0123456789abcdef0000",
            Some(1),
            Some(2),
        )),
    );
    assert!(
        normalize_validation_fee_policy_metadata(None, None, Some("1".to_owned()), None).is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(None, None, None, Some("2".to_owned())).is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(Some("7".to_owned()), None, None, None,).is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(
            Some("7".to_owned()),
            Some("0".repeat(64)),
            None,
            Some("2".to_owned()),
        )
        .is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(
            Some("x".to_owned()),
            Some("0".repeat(64)),
            None,
            None,
        )
        .is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(
            Some("7".to_owned()),
            Some("0".repeat(64)),
            Some("not-integer".to_owned()),
            None,
        )
        .is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(
            Some("7".to_owned()),
            Some("0".repeat(64)),
            Some("1".to_owned()),
            Some("not-integer".to_owned()),
        )
        .is_err()
    );
    assert!(
        normalize_validation_fee_policy_metadata(
            Some("7".to_owned()),
            Some("0".repeat(63)),
            None,
            None,
        )
        .is_err()
    );
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ZkRootsNegotiationCase {
    AliasJson,
    TieNorito,
    Norito,
    HigherJson,
    WildcardJson,
    ApplicationWildcardJson,
    VendorJson,
    ZeroQualityNoritoJson,
}
async fn assert_zk_roots_negotiation(case: ZkRootsNegotiationCase) {
    let (state, definition_id) = selector_state();
    let (asset_id, accept, expected_content_type, max) = match case {
        ZkRootsNegotiationCase::AliasJson => ("usd#main".to_owned(), None, "application/json", 5),
        ZkRootsNegotiationCase::TieNorito => (
            definition_id.to_string(),
            Some(HeaderValue::from_static(
                "application/json;q=0.7, application/x-norito;q=0.7",
            )),
            crate::utils::NORITO_MIME_TYPE,
            2,
        ),
        ZkRootsNegotiationCase::Norito => (
            definition_id.to_string(),
            Some(HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE)),
            crate::utils::NORITO_MIME_TYPE,
            2,
        ),
        ZkRootsNegotiationCase::HigherJson => (
            definition_id.to_string(),
            Some(HeaderValue::from_static(
                "application/x-norito;q=0.4, application/json;q=0.8",
            )),
            "application/json",
            2,
        ),
        ZkRootsNegotiationCase::WildcardJson => (
            definition_id.to_string(),
            Some(HeaderValue::from_static("*/*")),
            "application/json",
            2,
        ),
        ZkRootsNegotiationCase::ApplicationWildcardJson => (
            definition_id.to_string(),
            Some(HeaderValue::from_static("application/*")),
            "application/json",
            2,
        ),
        ZkRootsNegotiationCase::VendorJson => (
            definition_id.to_string(),
            Some(HeaderValue::from_static("application/problem+json")),
            "application/json",
            2,
        ),
        ZkRootsNegotiationCase::ZeroQualityNoritoJson => (
            definition_id.to_string(),
            Some(HeaderValue::from_static(
                "application/x-norito;q=0, application/json;q=0.6",
            )),
            "application/json",
            2,
        ),
    };
    let response = handle_v1_zk_roots(
        state,
        accept,
        crate::NoritoJson(ZkRootsGetRequestDto { asset_id, max }),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(expected_content_type)
    );
    if case == ZkRootsNegotiationCase::TieNorito {
        return;
    }
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let payload: ZkRootsGetResponseDto = if case == ZkRootsNegotiationCase::Norito {
        norito::decode_from_bytes(&bytes).unwrap()
    } else {
        norito::json::from_slice(&bytes).unwrap()
    };
    assert_empty_anchored_roots(&payload);
}
#[tokio::test]
async fn handle_v1_zk_roots_negotiates_supported_accept_headers() {
    for case in [
        ZkRootsNegotiationCase::AliasJson,
        ZkRootsNegotiationCase::TieNorito,
        ZkRootsNegotiationCase::Norito,
        ZkRootsNegotiationCase::HigherJson,
        ZkRootsNegotiationCase::WildcardJson,
        ZkRootsNegotiationCase::ApplicationWildcardJson,
        ZkRootsNegotiationCase::VendorJson,
        ZkRootsNegotiationCase::ZeroQualityNoritoJson,
    ] {
        assert_zk_roots_negotiation(case).await;
    }
}
#[derive(Clone, Copy)]
enum ZkRootsNotAcceptableCase {
    Unsupported,
    InvalidQuality,
    InvalidEncoding,
}
async fn assert_zk_roots_not_acceptable(case: ZkRootsNotAcceptableCase) {
    let (state, definition_id) = selector_state();
    let (accept, expected) = match case {
        ZkRootsNotAcceptableCase::Unsupported => (
            HeaderValue::from_static("text/plain"),
            "unsupported Accept header",
        ),
        ZkRootsNotAcceptableCase::InvalidQuality => (
            HeaderValue::from_static("application/json;q=bogus"),
            "invalid q-value",
        ),
        ZkRootsNotAcceptableCase::InvalidEncoding => (
            HeaderValue::from_bytes(b"\x80").unwrap(),
            "invalid Accept header encoding",
        ),
    };
    let response = handle_v1_zk_roots(
        state,
        Some(accept),
        crate::NoritoJson(ZkRootsGetRequestDto {
            asset_id: definition_id.to_string(),
            max: 1,
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert!(std::str::from_utf8(&bytes).unwrap().contains(expected));
}
#[tokio::test]
async fn handle_v1_zk_roots_rejects_unsupported_or_malformed_accept_headers() {
    for case in [
        ZkRootsNotAcceptableCase::Unsupported,
        ZkRootsNotAcceptableCase::InvalidQuality,
        ZkRootsNotAcceptableCase::InvalidEncoding,
    ] {
        assert_zk_roots_not_acceptable(case).await;
    }
}
#[tokio::test]
async fn handle_v1_zk_roots_rejects_blank_asset_selector() {
    let (state, _) = selector_state();
    let err = handle_v1_zk_roots(
        state,
        None,
        crate::NoritoJson(ZkRootsGetRequestDto {
            asset_id: "   ".to_owned(),
            max: 1,
        }),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err,
        Error::Query(iroha_data_model::ValidationFail::NotPermitted(ref message))
            if message.contains("invalid asset selector")
    ));
}
#[tokio::test]
async fn handle_v1_zk_roots_rejects_non_confidential_v2_asset() {
    let (state, definition_id) = selector_state();
    seed_zk_asset_frontier_for_test(
        &state,
        &definition_id,
        vec![[0xaa; 32]],
        "legacy-transfer-circuit",
        None,
    );
    let err = handle_v1_zk_roots(
        state,
        None,
        crate::NoritoJson(ZkRootsGetRequestDto {
            asset_id: definition_id.to_string(),
            max: 1,
        }),
    )
    .await
    .unwrap_err();
    assert_query_conversion_contains(err, "does not use the confidential-v2 Merkle tree");
}
#[tokio::test]
async fn handle_v1_zk_merkle_path_returns_batch_paths_in_request_order() {
    let (state, definition_id) = selector_state();
    let commitments = vec![[0x11; 32], [0x22; 32], [0x33; 32]];
    let root = seed_zk_asset_frontier_for_test(
        &state,
        &definition_id,
        commitments.clone(),
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        None,
    );
    let response = handle_v1_zk_merkle_path(
        state,
        None,
        crate::NoritoJson(ZkMerklePathGetRequestDto {
            asset_id: "usd#main".to_owned(),
            commitments: vec![
                hex::encode(commitments[2]),
                format!("0x{}", hex::encode(commitments[0])),
            ],
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let payload: ZkMerklePathGetResponseDto = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(payload.root, hex::encode(root));
    assert_eq!(payload.frontier_len, commitments.len() as u32);
    assert_eq!(
        payload.tree_depth,
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 as u32
    );
    assert_eq!(payload.paths.len(), 2);
    assert_eq!(payload.paths[0].commitment, hex::encode(commitments[2]));
    assert_eq!(payload.paths[0].leaf_index, 2);
    assert_eq!(payload.paths[1].commitment, hex::encode(commitments[0]));
    assert_eq!(payload.paths[1].leaf_index, 0);
    let expected =
        iroha_core::zk::confidential_v2::compute_confidential_merkle_path_v2(&commitments, 2)
            .unwrap();
    assert_eq!(
        payload.paths[0].siblings,
        expected
            .siblings
            .iter()
            .map(hex::encode)
            .collect::<Vec<_>>()
    );
    assert_eq!(payload.paths[0].directions, expected.directions);
    assert_eq!(
        payload.paths[0].witness_nodes,
        expected
            .witness_nodes
            .iter()
            .map(hex::encode)
            .collect::<Vec<_>>()
    );
    assert_eq!(payload.paths[0].root, hex::encode(expected.root));
    let next_zero_path = payload.next_zero_path.as_ref().unwrap();
    assert_eq!(next_zero_path.commitment, hex::encode([0u8; 32]));
    assert_eq!(next_zero_path.leaf_index, commitments.len() as u32);
    let expected_zero = iroha_core::zk::confidential_v2::compute_confidential_merkle_path_v2(
        &commitments,
        commitments.len(),
    )
    .unwrap();
    assert_eq!(next_zero_path.root, hex::encode(expected_zero.root));
}
#[tokio::test]
async fn handle_v1_zk_merkle_path_negotiates_norito_response_when_requested() {
    let (state, definition_id) = selector_state();
    let commitments = vec![[0x44; 32]];
    seed_zk_asset_frontier_for_test(
        &state,
        &definition_id,
        commitments.clone(),
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        None,
    );
    let response = handle_v1_zk_merkle_path(
        state,
        Some(HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE)),
        crate::NoritoJson(ZkMerklePathGetRequestDto {
            asset_id: definition_id.to_string(),
            commitments: vec![hex::encode(commitments[0])],
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let payload: ZkMerklePathGetResponseDto = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(payload.frontier_len, 1);
    assert_eq!(payload.paths.len(), 1);
    assert_eq!(payload.paths[0].leaf_index, 0);
    assert_eq!(payload.next_zero_path.as_ref().unwrap().leaf_index, 1);
}
#[tokio::test]
async fn handle_v1_zk_merkle_path_returns_current_root_for_empty_request() {
    let (state, definition_id) = selector_state();
    let commitments = vec![[0x55; 32]];
    let root = seed_zk_asset_frontier_for_test(
        &state,
        &definition_id,
        commitments.clone(),
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        None,
    );
    let response = handle_v1_zk_merkle_path(
        state,
        None,
        crate::NoritoJson(ZkMerklePathGetRequestDto {
            asset_id: definition_id.to_string(),
            commitments: Vec::new(),
        }),
    )
    .await
    .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let payload: ZkMerklePathGetResponseDto = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(payload.root, hex::encode(root));
    assert!(payload.paths.is_empty());
    assert_eq!(
        payload.next_zero_path.as_ref().unwrap().leaf_index,
        commitments.len() as u32
    );
}
#[derive(Clone, Copy)]
enum ZkMerklePathRejection {
    MissingState,
    MissingCommitment,
    DuplicateRequest,
    AmbiguousFrontier,
    MalformedCommitment,
    OversizedBatch,
    NonConfidentialV2,
    RootHistoryMismatch,
}
async fn assert_zk_merkle_path_rejected(case: ZkMerklePathRejection) {
    let (state, definition_id) = selector_state();
    let circuit_id = iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID;
    let commitments = match case {
        ZkMerklePathRejection::MissingState => vec![hex::encode([0x66; 32])],
        ZkMerklePathRejection::MissingCommitment => {
            seed_zk_asset_frontier_for_test(
                &state,
                &definition_id,
                vec![[0x77; 32]],
                circuit_id,
                None,
            );
            vec![hex::encode([0x78; 32])]
        }
        ZkMerklePathRejection::DuplicateRequest => {
            vec![hex::encode([0x88; 32]), hex::encode([0x88; 32])]
        }
        ZkMerklePathRejection::AmbiguousFrontier => {
            seed_zk_asset_frontier_for_test(
                &state,
                &definition_id,
                vec![[0x99; 32], [0x99; 32]],
                circuit_id,
                None,
            );
            vec![hex::encode([0x99; 32])]
        }
        ZkMerklePathRejection::MalformedCommitment => vec!["0x1234".to_owned()],
        ZkMerklePathRejection::OversizedBatch => (0..=ZK_MERKLE_PATH_MAX_COMMITMENTS)
            .map(|index| hex::encode([index as u8; 32]))
            .collect(),
        ZkMerklePathRejection::NonConfidentialV2 => {
            seed_zk_asset_frontier_for_test(
                &state,
                &definition_id,
                vec![[0xaa; 32]],
                "legacy-transfer-circuit",
                None,
            );
            vec![hex::encode([0xaa; 32])]
        }
        ZkMerklePathRejection::RootHistoryMismatch => {
            seed_zk_asset_frontier_for_test(
                &state,
                &definition_id,
                vec![[0xbb; 32]],
                circuit_id,
                Some([0xcc; 32]),
            );
            vec![hex::encode([0xbb; 32])]
        }
    };
    let error = handle_v1_zk_merkle_path(
        state,
        None,
        crate::NoritoJson(ZkMerklePathGetRequestDto {
            asset_id: definition_id.to_string(),
            commitments,
        }),
    )
    .await
    .unwrap_err();
    match case {
        ZkMerklePathRejection::MissingState | ZkMerklePathRejection::MissingCommitment => {
            assert!(matches!(
                error,
                Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                    iroha_data_model::query::error::QueryExecutionFail::NotFound
                ))
            ));
        }
        ZkMerklePathRejection::DuplicateRequest => {
            assert_query_conversion_contains(error, "duplicates an earlier request entry");
        }
        ZkMerklePathRejection::AmbiguousFrontier => {
            assert_query_conversion_contains(error, "appears more than once");
        }
        ZkMerklePathRejection::MalformedCommitment => {
            assert_query_conversion_contains(error, "must be 32-byte hex");
        }
        ZkMerklePathRejection::OversizedBatch => {
            assert_query_conversion_contains(error, "supports at most");
        }
        ZkMerklePathRejection::NonConfidentialV2 => {
            assert_query_conversion_contains(error, "does not use the confidential-v2 Merkle tree");
        }
        ZkMerklePathRejection::RootHistoryMismatch => {
            assert_query_conversion_contains(error, "root history does not match");
        }
    }
}
#[tokio::test]
async fn handle_v1_zk_merkle_path_rejects_invalid_state_and_requests() {
    for case in [
        ZkMerklePathRejection::MissingState,
        ZkMerklePathRejection::MissingCommitment,
        ZkMerklePathRejection::DuplicateRequest,
        ZkMerklePathRejection::AmbiguousFrontier,
        ZkMerklePathRejection::MalformedCommitment,
        ZkMerklePathRejection::OversizedBatch,
        ZkMerklePathRejection::NonConfidentialV2,
        ZkMerklePathRejection::RootHistoryMismatch,
    ] {
        assert_zk_merkle_path_rejected(case).await;
    }
}
