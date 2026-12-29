use super::*;
use iroha_data_model::{isi::TransferBox, transaction::executable::Executable};
use iroha_version::codec::DecodeVersioned as _;
const NOW_MS: u64 = 1_700_000_000_000;
fn fixture_keypair(seed: u8) -> KeyPair {
    checked_routing_fixture_keypair(
        seed,
        Algorithm::Ed25519,
        "derive asset-transfer request fixture key",
    )
}
fn fixture_request(authority_keypair: &KeyPair) -> AssetTransferRequestDto {
    let destination = AccountId::new(fixture_keypair(0x32).public_key().clone());
    AssetTransferRequestDto {
        authority: AccountId::new(authority_keypair.public_key().clone()).to_string(),
        asset_definition_id: test_asset_definition_literal_from_hex(
            "00112233445546778899aabbccddeeff",
        ),
        asset_balance_scope: "dataspace:10".to_owned(),
        amount: "1.25".parse().unwrap(),
        destination: destination.to_string(),
        memo: Some("invoice 42".to_owned()),
        fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        creation_time_ms: NOW_MS - 1_000,
        transaction_ttl_ms: 60_000,
        public_key_hex: None,
        signature_base64: None,
    }
}
fn submission_components() -> (Arc<CoreState>, Arc<Queue>, Arc<ChainId>, MaybeTelemetry) {
    let state = Arc::new(CoreState::new_for_testing(
        iroha_core::state::World::default(),
        Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    ));
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue = Arc::new(Queue::from_config(
        iroha_config::parameters::actual::Queue::default(),
        events,
    ));
    (
        state,
        queue,
        Arc::new(ChainId::from("asset-transfer-test")),
        MaybeTelemetry::disabled(),
    )
}
fn asset_transfer_conversion_message(error: Error) -> String {
    let Error::Query(iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
    )) = error
    else {
        panic!("expected asset-transfer conversion error, got {error:?}")
    };
    message
}
fn signed_fixture_request(
    authority_keypair: &KeyPair,
    creation_time_ms: u64,
    transaction_ttl_ms: u64,
) -> (AssetTransferRequestDto, HashOf<SignedTransaction>) {
    use base64::Engine as _;
    let chain_id = ChainId::from("asset-transfer-test");
    let mut request = fixture_request(authority_keypair);
    request.creation_time_ms = creation_time_ms;
    request.transaction_ttl_ms = transaction_ttl_ms;
    let (transfer, signing_state) =
        normalize_asset_transfer_request_shape(&chain_id, request.clone()).unwrap();
    assert!(matches!(signing_state, AssetTransferSigningState::Prepare));
    let builder = transfer.transaction_builder(&chain_id);
    let signature = Signature::try_new(
        authority_keypair.private_key(),
        &builder.payload_hash_bytes(),
    )
    .unwrap();
    let transaction = builder.build_with_signature(signature.clone());
    transaction.verify_signature().unwrap();
    request.public_key_hex = Some(hex::encode(authority_keypair.public_key().to_bytes().1));
    request.signature_base64 =
        Some(base64::engine::general_purpose::STANDARD.encode(signature.payload()));
    (request, transaction.hash())
}
fn mark_asset_transfer_committed(
    state: &CoreState,
    transaction_hash: HashOf<SignedTransaction>,
    height: u64,
) {
    let height = height.max(1);
    let header = BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, None, 0, 0);
    let mut block = state.block(header);
    block.transactions.insert_block(
        std::iter::once(transaction_hash).collect(),
        NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap(),
    );
    block.commit().unwrap();
}
fn normalize(
    request: AssetTransferRequestDto,
) -> Result<(NormalizedAssetTransfer, AssetTransferSigningState)> {
    normalize_asset_transfer_request(&ChainId::from("asset-transfer-test"), request, NOW_MS)
}
#[test]
fn request_json_rejects_unknown_or_legacy_signing_fields() {
    let request = fixture_request(&fixture_keypair(0x31));
    let encoded = norito::json::to_json(&request).unwrap();
    let authority_json = norito::json::to_json(&request.authority).unwrap();
    let duplicate = format!(
        "{{\"authority\":{authority_json},{}",
        encoded.strip_prefix('{').unwrap()
    );
    assert!(norito::json::from_str::<AssetTransferRequestDto>(&duplicate).is_err());
    let trailing = format!("{encoded} true");
    assert!(norito::json::from_str::<AssetTransferRequestDto>(&trailing).is_err());
    let mut value = norito::json::from_str::<Value>(&encoded).unwrap();
    for field in [
        "private_key",
        "nonce",
        "metadata",
        "signature_b64",
        "asset_id",
        "scope",
        "to",
        "fee_sponsor",
        "gas_asset_id",
        "gas_limit",
    ] {
        value
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), Value::Null);
        let hostile = norito::json::to_json(&value).unwrap();
        assert!(norito::json::from_str::<AssetTransferRequestDto>(&hostile).is_err());
        value.as_object_mut().unwrap().remove(field);
    }
}
#[test]
fn normalized_builder_contains_exactly_one_scoped_numeric_transfer() {
    let authority_keypair = fixture_keypair(0x34);
    let (transfer, state) = normalize(fixture_request(&authority_keypair)).unwrap();
    assert!(matches!(state, AssetTransferSigningState::Prepare));
    let transaction = transfer
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .try_sign(authority_keypair.private_key())
        .unwrap();
    transaction.verify_signature().unwrap();
    assert_eq!(transaction.authority(), &transfer.authority);
    assert_eq!(
        transaction.creation_time(),
        Duration::from_millis(NOW_MS - 1_000)
    );
    assert_eq!(
        transaction.time_to_live(),
        Some(Duration::from_millis(60_000))
    );
    assert!(transaction.nonce().is_none());
    assert!(transaction.attachments().is_none());
    assert!(transaction.multisig_signatures().is_none());
    assert_eq!(transaction.metadata().iter().len(), 1);
    assert_eq!(
        transaction
            .metadata()
            .get(&Name::from_str("memo").unwrap())
            .and_then(|value| value.clone().try_into_any_norito::<String>().ok())
            .as_deref(),
        Some("invoice 42")
    );
    assert!(transaction.metadata().get("fee_sponsor").is_none());
    assert_eq!(transaction.payload().fee_payment, transfer.fee_payment);
    let Executable::Instructions(instructions) = transaction.instructions() else {
        panic!("asset transfer must use an instruction executable")
    };
    assert_eq!(instructions.len(), 1);
    let TransferBox::Asset(instruction) = instructions[0]
        .as_any()
        .downcast_ref::<TransferBox>()
        .unwrap()
    else {
        panic!("instruction must be an asset-numeric transfer")
    };
    assert_eq!(instruction.source.account(), &transfer.authority);
    assert_eq!(
        instruction.source.definition(),
        &transfer.asset_definition_id
    );
    assert_eq!(
        instruction.source.scope(),
        &iroha_data_model::asset::AssetBalanceScope::Dataspace(DataSpaceId::new(10))
    );
    assert_eq!(instruction.object.to_string(), "1.25");
    assert_eq!(instruction.destination, transfer.destination);
}
#[test]
fn prepare_scaffold_is_versioned_and_final_signature_changes_only_envelope_hashes() {
    let authority_keypair = fixture_keypair(0x35);
    let (transfer, _) = normalize(fixture_request(&authority_keypair)).unwrap();
    let scaffold = sign_app_api_scaffold_transaction(
        transfer.transaction_builder(&ChainId::from("asset-transfer-test")),
        transfer.authority.clone(),
        "asset transfer test",
    )
    .unwrap();
    let versioned = scaffold.encode_versioned();
    let decoded = SignedTransaction::decode_all_versioned(&versioned).unwrap();
    assert_eq!(decoded.payload(), scaffold.payload());
    let signature = Signature::try_new(
        authority_keypair.private_key(),
        HashOf::new(scaffold.payload()).as_ref(),
    )
    .unwrap();
    let final_transaction = transfer
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .build_with_signature(signature);
    final_transaction.verify_signature().unwrap();
    assert_eq!(final_transaction.payload(), scaffold.payload());
    assert_eq!(
        HashOf::new(final_transaction.payload()),
        HashOf::new(scaffold.payload())
    );
    assert_ne!(final_transaction.hash(), scaffold.hash());
    assert_ne!(
        final_transaction.hash_as_entrypoint(),
        scaffold.hash_as_entrypoint()
    );
}
#[test]
fn signing_state_requires_exact_pair_and_matching_authority() {
    use base64::Engine as _;
    let authority_keypair = fixture_keypair(0x36);
    let mut request = fixture_request(&authority_keypair);
    request.public_key_hex = Some(hex::encode(authority_keypair.public_key().to_bytes().1));
    assert!(normalize(request).is_err());
    let mut request = fixture_request(&authority_keypair);
    request.signature_base64 =
        Some(base64::engine::general_purpose::STANDARD.encode([0x55_u8; 64]));
    assert!(normalize(request).is_err());
    let other = fixture_keypair(0x37);
    let mut request = fixture_request(&authority_keypair);
    request.public_key_hex = Some(hex::encode(other.public_key().to_bytes().1));
    request.signature_base64 =
        Some(base64::engine::general_purpose::STANDARD.encode([0x55_u8; 64]));
    assert!(normalize(request).is_err());
    let (prepared, _) = normalize(fixture_request(&authority_keypair)).unwrap();
    let signing_hash = prepared
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .payload_hash_bytes();
    let exact_signature =
        Signature::try_new(authority_keypair.private_key(), &signing_hash).unwrap();
    let signature_base64 =
        base64::engine::general_purpose::STANDARD.encode(exact_signature.payload());
    let mut request = fixture_request(&authority_keypair);
    request.public_key_hex = Some(hex::encode(authority_keypair.public_key().to_bytes().1));
    request.signature_base64 = Some(signature_base64.clone());
    let (submitted, state) = normalize(request).unwrap();
    let AssetTransferSigningState::Submit { signature, .. } = state else {
        panic!("exact signing pair must select submit")
    };
    submitted
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .build_with_signature(signature)
        .verify_signature()
        .unwrap();
    let mut request = fixture_request(&authority_keypair);
    request.amount = 2_u64.into();
    request.public_key_hex = Some(hex::encode(authority_keypair.public_key().to_bytes().1));
    request.signature_base64 = Some(signature_base64);
    let (tampered, state) = normalize(request).unwrap();
    let AssetTransferSigningState::Submit { signature, .. } = state else {
        panic!("complete signing fields select submit")
    };
    assert!(
        tampered
            .transaction_builder(&ChainId::from("asset-transfer-test"))
            .build_with_signature(signature)
            .verify_signature()
            .is_err()
    );
}
#[test]
fn detached_signature_rejects_every_signed_field_substitution() {
    use base64::Engine as _;
    let authority_keypair = fixture_keypair(0x3A);
    let base_request = fixture_request(&authority_keypair);
    let (prepared, _) = normalize(base_request.clone()).unwrap();
    let signing_hash = prepared
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .payload_hash_bytes();
    let signature = Signature::try_new(authority_keypair.private_key(), &signing_hash).unwrap();
    let public_key_hex = hex::encode(authority_keypair.public_key().to_bytes().1);
    let signature_base64 = base64::engine::general_purpose::STANDARD.encode(signature.payload());
    let mut hostile = Vec::new();
    let mut changed = base_request.clone();
    changed.authority = AccountId::new(fixture_keypair(0x40).public_key().clone()).to_string();
    hostile.push(("authority", changed));
    let mut changed = base_request.clone();
    changed.asset_definition_id =
        test_asset_definition_literal_from_hex("10112233445546778899aabbccddeeff");
    hostile.push(("asset definition", changed));
    let mut changed = base_request.clone();
    changed.asset_balance_scope = "global".to_owned();
    hostile.push(("asset scope/source asset", changed));
    let mut changed = base_request.clone();
    changed.amount = 2_u64.into();
    hostile.push(("amount", changed));
    let mut changed = base_request.clone();
    changed.destination = AccountId::new(fixture_keypair(0x41).public_key().clone()).to_string();
    hostile.push(("destination", changed));
    let mut changed = base_request.clone();
    changed.memo = Some("changed memo".to_owned());
    hostile.push(("memo metadata", changed));
    let mut changed = base_request.clone();
    changed.fee_payment =
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(42));
    hostile.push(("fee payment", changed));
    let mut changed = base_request.clone();
    changed.creation_time_ms -= 1;
    hostile.push(("creation time", changed));
    let mut changed = base_request;
    changed.transaction_ttl_ms += 1;
    hostile.push(("transaction TTL", changed));
    for (field, mut request) in hostile {
        request.public_key_hex = Some(public_key_hex.clone());
        request.signature_base64 = Some(signature_base64.clone());
        match normalize(request) {
            Err(_) => {
                assert_eq!(field, "authority");
            }
            Ok((transfer, AssetTransferSigningState::Submit { signature, .. })) => {
                assert!(
                    transfer
                        .transaction_builder(&ChainId::from("asset-transfer-test"))
                        .build_with_signature(signature)
                        .verify_signature()
                        .is_err()
                );
            }
            Ok((_, AssetTransferSigningState::Prepare)) => {
                panic!("complete signing fields unexpectedly selected prepare for `{field}`")
            }
        }
    }
}
#[test]
fn public_key_signature_and_identifier_encodings_are_exact() {
    use base64::Engine as _;
    let authority_keypair = fixture_keypair(0x3B);
    let (prepared, _) = normalize(fixture_request(&authority_keypair)).unwrap();
    let signing_hash = prepared
        .transaction_builder(&ChainId::from("asset-transfer-test"))
        .payload_hash_bytes();
    let signature = Signature::try_new(authority_keypair.private_key(), &signing_hash).unwrap();
    let public_key_hex = hex::encode(authority_keypair.public_key().to_bytes().1);
    let signature_base64 = base64::engine::general_purpose::STANDARD.encode(signature.payload());
    for malformed_key in [
        "0".repeat(64),
        "A".repeat(64),
        format!("0x{}", &public_key_hex[..62]),
        public_key_hex[..63].to_owned(),
        format!("{}g", &public_key_hex[..63]),
    ] {
        let mut request = fixture_request(&authority_keypair);
        request.public_key_hex = Some(malformed_key.clone());
        request.signature_base64 = Some(signature_base64.clone());
        assert!(normalize(request).is_err());
    }
    let url_safe = base64::engine::general_purpose::STANDARD
        .encode([0xFB_u8; 64])
        .replace('+', "-")
        .replace('/', "_");
    for malformed_signature in [
        base64::engine::general_purpose::STANDARD.encode([0_u8; 64]),
        base64::engine::general_purpose::STANDARD.encode([1_u8; 63]),
        base64::engine::general_purpose::STANDARD.encode([1_u8; 65]),
        "!".repeat(88),
        signature_base64.trim_end_matches('=').to_owned(),
        format!("{signature_base64}\n"),
        url_safe,
    ] {
        let mut request = fixture_request(&authority_keypair);
        request.public_key_hex = Some(public_key_hex.clone());
        request.signature_base64 = Some(malformed_signature.clone());
        assert!(normalize(request).is_err());
    }
    for malformed_account in [
        String::new(),
        "alice@wonderland".to_owned(),
        format!(" {}", prepared.authority),
        format!("{} ", prepared.authority),
        "a".repeat(ASSET_TRANSFER_MAX_ACCOUNT_LITERAL_BYTES + 1),
    ] {
        let mut request = fixture_request(&authority_keypair);
        request.destination = malformed_account.clone();
        assert!(normalize(request).is_err());
    }
    for malformed_definition in [
        String::new(),
        format!("0x{}", prepared.asset_definition_id),
        format!("{} ", prepared.asset_definition_id),
        "1".repeat(ASSET_TRANSFER_MAX_DEFINITION_LITERAL_BYTES + 1),
    ] {
        let mut request = fixture_request(&authority_keypair);
        request.asset_definition_id = malformed_definition.clone();
        assert!(normalize(request).is_err());
    }
}
#[test]
fn scope_amount_memo_and_time_are_strictly_canonical_and_bounded() {
    let authority_keypair = fixture_keypair(0x38);
    for scope in [
        "Global",
        " global",
        "global ",
        "dataspace:",
        "dataspace:01",
        "dataspace:+1",
        "dataspace:18446744073709551616",
    ] {
        let mut request = fixture_request(&authority_keypair);
        request.asset_balance_scope = scope.to_owned();
        assert!(normalize(request).is_err());
    }
    for amount in ["", "0", "-1", "+1", "01", "1.0", "1e0", " 1", "1 "] {
        let mut request = norito::json::to_value(&fixture_request(&authority_keypair)).unwrap();
        request
            .as_object_mut()
            .unwrap()
            .insert("amount".to_owned(), Value::String(amount.to_owned()));
        assert!(norito::json::from_value::<AssetTransferRequestDto>(request).is_err());
    }
    for memo in [String::new(), "line\nbreak".to_owned(), "x".repeat(257)] {
        let mut request = fixture_request(&authority_keypair);
        request.memo = Some(memo);
        assert!(normalize(request).is_err());
    }
    let mut request = fixture_request(&authority_keypair);
    request.creation_time_ms = NOW_MS - ASSET_TRANSFER_MAX_CREATION_AGE_MS - 1;
    assert!(normalize(request).is_err());
    let mut request = fixture_request(&authority_keypair);
    request.creation_time_ms = NOW_MS + ASSET_TRANSFER_MAX_FUTURE_SKEW_MS + 1;
    assert!(normalize(request).is_err());
    let mut request = fixture_request(&authority_keypair);
    request.transaction_ttl_ms = 0;
    assert!(normalize(request).is_err());
    let mut request = fixture_request(&authority_keypair);
    request.transaction_ttl_ms = ASSET_TRANSFER_MAX_TTL_MS + 1;
    assert!(normalize(request).is_err());
    let mut request = fixture_request(&authority_keypair);
    request.creation_time_ms = NOW_MS - 1_000;
    request.transaction_ttl_ms = 1_000;
    assert!(normalize(request).is_err());
}
#[test]
fn exact_scope_memo_and_clock_boundaries_are_accepted() {
    let authority_keypair = fixture_keypair(0x39);
    for scope in ["global", "dataspace:0", "dataspace:18446744073709551615"] {
        let mut request = fixture_request(&authority_keypair);
        request.asset_balance_scope = scope.to_owned();
        assert!(normalize(request).is_ok());
    }
    let mut request = fixture_request(&authority_keypair);
    request.memo = Some("é".repeat(ASSET_TRANSFER_MAX_MEMO_BYTES / 2));
    assert_eq!(
        request.memo.as_ref().unwrap().len(),
        ASSET_TRANSFER_MAX_MEMO_BYTES
    );
    assert!(normalize(request).is_ok());
    let mut oldest = fixture_request(&authority_keypair);
    oldest.creation_time_ms = NOW_MS - ASSET_TRANSFER_MAX_CREATION_AGE_MS;
    oldest.transaction_ttl_ms = ASSET_TRANSFER_MAX_TTL_MS;
    assert!(normalize(oldest).is_ok());
    let mut newest = fixture_request(&authority_keypair);
    newest.creation_time_ms = NOW_MS + ASSET_TRANSFER_MAX_FUTURE_SKEW_MS;
    newest.transaction_ttl_ms = 1;
    assert!(normalize(newest).is_ok());
}
#[tokio::test]
async fn exact_queued_replay_is_idempotent_but_signed_field_substitution_is_not() {
    let (state, queue, chain_id, telemetry) = submission_components();
    let authority_keypair = fixture_keypair(0x43);
    let now_ms = current_time_millis();
    let (request, transaction_hash) = signed_fixture_request(&authority_keypair, now_ms, 60_000);
    let first = submit_asset_transfer_request(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry.clone(),
        request.clone(),
        "/v1/assets/transfer",
    )
    .await
    .unwrap();
    assert_eq!(
        first.transaction_hash_hex,
        Some(hex::encode(transaction_hash.as_ref()))
    );
    assert_eq!(queue.active_len(), 1);
    let replay = submit_asset_transfer_request(
        chain_id,
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry.clone(),
        request.clone(),
        "/v1/assets/transfer",
    )
    .await
    .unwrap();
    let replay_status = replay.pipeline_status.unwrap();
    assert_eq!(replay_status.status.kind, "Queued");
    assert_eq!(replay_status.resolved_from, "queue");
    assert_eq!(replay.receipt.status, "submitted");
    assert_eq!(queue.active_len(), 1);
    let mut substituted = request;
    substituted.amount = 2_u64.into();
    let substitution_error = submit_asset_transfer_request(
        Arc::new(ChainId::from("asset-transfer-test")),
        Arc::clone(&queue),
        state,
        telemetry,
        substituted,
        "/v1/assets/transfer",
    )
    .await
    .unwrap_err();
    let substitution_message = asset_transfer_conversion_message(substitution_error);
    assert!(substitution_message.contains("detached signature verification failed"));
    assert_eq!(queue.active_len(), 1);
}
#[tokio::test]
async fn concurrent_exact_replays_converge_on_one_queue_entry() {
    let (state, queue, chain_id, telemetry) = submission_components();
    let authority_keypair = fixture_keypair(0x46);
    let (request, transaction_hash) =
        signed_fixture_request(&authority_keypair, current_time_millis(), 60_000);
    let expected_transaction_hash_hex = hex::encode(transaction_hash.as_ref());
    let first = submit_asset_transfer_request(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry.clone(),
        request.clone(),
        "/v1/assets/transfer",
    );
    let second = submit_asset_transfer_request(
        chain_id,
        Arc::clone(&queue),
        state,
        telemetry,
        request,
        "/v1/assets/transfer",
    );
    let (first, second) = tokio::join!(first, second);
    for response in [first.unwrap(), second.unwrap()] {
        assert_eq!(
            response.transaction_hash_hex.as_deref(),
            Some(expected_transaction_hash_hex.as_str())
        );
        let status = response.pipeline_status.unwrap();
        assert_eq!(status.status.kind, "Queued");
        assert_eq!(status.resolved_from, "queue");
    }
    assert_eq!(queue.active_len(), 1);
}
#[tokio::test]
async fn exact_applied_replay_survives_expiry_but_unknown_expired_transaction_fails() {
    let (state, queue, chain_id, telemetry) = submission_components();
    let now_ms = current_time_millis();
    let creation_time_ms = now_ms.saturating_sub(ASSET_TRANSFER_MAX_TTL_MS + 1);
    let (request, transaction_hash) = signed_fixture_request(
        &fixture_keypair(0x44),
        creation_time_ms,
        ASSET_TRANSFER_MAX_TTL_MS,
    );
    mark_asset_transfer_committed(state.as_ref(), transaction_hash, 1);
    let replay = submit_asset_transfer_request(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry.clone(),
        request,
        "/v1/assets/transfer",
    )
    .await
    .unwrap();
    let replay_status = replay.pipeline_status.unwrap();
    assert_eq!(replay_status.status.kind, "Applied");
    assert_eq!(replay_status.status.block_height, Some(1));
    assert_eq!(replay_status.resolved_from, "state");
    assert_eq!(replay.receipt.status, "applied");
    assert_eq!(queue.active_len(), 0);
    let (unknown_request, unknown_hash) = signed_fixture_request(
        &fixture_keypair(0x45),
        creation_time_ms,
        ASSET_TRANSFER_MAX_TTL_MS,
    );
    assert_ne!(unknown_hash, transaction_hash);
    let expiry_error = submit_asset_transfer_request(
        chain_id,
        Arc::clone(&queue),
        state,
        telemetry,
        unknown_request,
        "/v1/assets/transfer",
    )
    .await
    .unwrap_err();
    let expiry_message = asset_transfer_conversion_message(expiry_error);
    assert!(expiry_message.contains("no more than 5 minutes old"));
    assert_eq!(queue.active_len(), 0);
}
