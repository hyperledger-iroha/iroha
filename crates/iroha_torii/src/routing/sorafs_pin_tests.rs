use super::*;
use iroha_data_model::prelude as dm;
fn checked_pin_keypair(seed: u8) -> iroha_crypto::KeyPair {
    checked_routing_fixture_keypair(seed, iroha_crypto::Algorithm::Ed25519, "pin test fixture")
}
fn default_manifest() -> ManifestV1 {
    use sorafs_manifest::{ManifestBuilder, PinPolicy};
    let mut manifest = ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0xAA; 32]))
        .dag_codec(sorafs_manifest::DagCodecId(
            sorafs_manifest::MANIFEST_DAG_CODEC,
        ))
        .chunking_from_registry(sorafs_manifest::ProfileId(1))
        .chunk_digest_sha3_256([0xCD; 32])
        .por_root([0xCE; 32])
        .content_length(1024)
        .car_digest([0xAB; 32])
        .car_size(4096)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: sorafs_manifest::StorageClass::Hot,
            retention_epoch: 42,
        })
        .build()
        .unwrap();
    let keypair = checked_pin_keypair(0x11);
    let digest = manifest.digest().unwrap();
    let signature =
        iroha_crypto::Signature::try_new(keypair.private_key(), digest.as_bytes()).unwrap();
    let (_, signer) = keypair.public_key().try_to_bytes().unwrap();
    manifest.governance = sorafs_manifest::GovernanceProofs {
        council_signatures: vec![sorafs_manifest::CouncilSignature {
            signer: signer.try_into().unwrap(),
            signature: signature.payload().to_vec(),
        }],
    };
    manifest
}
fn instruction_from_manifest(
    manifest: &ManifestV1,
) -> iroha_data_model::isi::sorafs::RegisterPinManifest {
    iroha_data_model::isi::sorafs::RegisterPinManifest::new(
        manifest.encode().unwrap(),
        5,
        None,
        None,
    )
}
fn transaction_from_instructions(
    chain_id: &dm::ChainId,
    instructions: impl IntoIterator<Item = dm::InstructionBox>,
) -> SignedTransaction {
    let key_pair = checked_pin_keypair(0x78);
    dm::TransactionBuilder::new(
        chain_id.clone(),
        dm::AccountId::new(key_pair.public_key().clone()).into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(key_pair.private_key())
}
fn transaction_from_manifest(chain_id: &dm::ChainId, manifest: &ManifestV1) -> SignedTransaction {
    transaction_from_instructions(
        chain_id,
        [dm::InstructionBox::from(instruction_from_manifest(
            manifest,
        ))],
    )
}
fn handler_context<F>(
    configure_state: F,
) -> (
    Arc<iroha_data_model::ChainId>,
    Arc<iroha_core::queue::Queue>,
    Arc<iroha_core::state::State>,
    MaybeTelemetry,
)
where
    F: FnOnce(&mut iroha_core::state::State),
{
    let kura = iroha_core::kura::Kura::blank_kura_for_testing();
    let query = iroha_core::query::store::LiveQueryStore::start_test();
    let mut state =
        iroha_core::state::State::new_for_testing(iroha_core::state::World::default(), kura, query);
    configure_state(&mut state);
    let state = Arc::new(state);
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let queue = Arc::new(iroha_core::queue::Queue::from_config(queue_cfg, events));
    let chain_id: Arc<iroha_data_model::ChainId> = Arc::new("chain".parse().unwrap());
    #[cfg(feature = "telemetry")]
    let telemetry = MaybeTelemetry::for_tests();
    #[cfg(not(feature = "telemetry"))]
    let telemetry = MaybeTelemetry::disabled();
    (chain_id, queue, state, telemetry)
}
fn conversion_message(err: Error) -> String {
    match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => message,
        other => panic!("unexpected error: {other:?}"),
    }
}
fn app_validation_error(err: Error) -> (&'static str, String) {
    match err {
        Error::AppQueryValidation { code, message } => (code, message),
        other => panic!("unexpected error: {other:?}"),
    }
}
#[test]
fn manifest_policy_helpers_round_trip_all_storage_classes() {
    use iroha_data_model::sorafs::pin_registry::StorageClass as DmStorageClass;
    let cases = [
        (ManifestStorageClass::Hot, DmStorageClass::Hot),
        (ManifestStorageClass::Warm, DmStorageClass::Warm),
        (ManifestStorageClass::Cold, DmStorageClass::Cold),
    ];
    for (manifest_storage_class, dm_storage_class) in cases {
        let manifest_policy = ManifestPinPolicy {
            min_replicas: 3,
            storage_class: manifest_storage_class,
            retention_epoch: 42,
        };
        let dm_policy = convert_manifest_policy(&manifest_policy);
        assert_eq!(dm_policy.min_replicas, 3);
        assert_eq!(dm_policy.storage_class, dm_storage_class);
        assert_eq!(dm_policy.retention_epoch, 42);
    }
}
#[test]
fn parse_hex_array_accepts_prefixed_hex() {
    let parsed = parse_hex_array::<4>("0xdeadbeef", "manifest_digest_hex").unwrap();
    assert_eq!(parsed, [0xDE, 0xAD, 0xBE, 0xEF]);
}
#[test]
fn parse_hex_array_rejects_invalid_hex_with_field_name() {
    let err = parse_hex_array::<4>("zz", "manifest_digest_hex").unwrap_err();
    let message = match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => message,
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(message.contains("manifest_digest_hex"));
}
#[test]
fn parse_hex_array_rejects_wrong_length_with_expected_size() {
    let err = parse_hex_array::<4>("abcd", "chunk_digest_sha3_256").unwrap_err();
    let message = match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => message,
        other => panic!("unexpected error: {other:?}"),
    };
    assert!(message.contains("chunk_digest_sha3_256") && message.contains("4 bytes"));
}
#[tokio::test]
async fn sorafs_pin_validation_error_emits_stable_norito_envelope_code() {
    let response = sorafs_pin_validation_error(
        "sorafs_pin_manifest_payload_base64_invalid",
        "manifest_payload must be canonical padded base64",
    )
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let envelope = norito::decode_from_bytes::<crate::ErrorEnvelope>(&bytes).unwrap();
    assert_eq!(
        envelope.code(),
        "sorafs_pin_manifest_payload_base64_invalid"
    );
    assert_eq!(
        envelope.message(),
        "manifest_payload must be canonical padded base64"
    );
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn register_manifest_handler_accepts_request() {
    let manifest = default_manifest();
    let (chain_id, queue, state, telemetry) = handler_context(|_| {});
    let transaction = transaction_from_manifest(chain_id.as_ref(), &manifest);
    let expected_tx_hash = hex::encode(transaction.hash().as_ref());
    let resp = handle_post_sorafs_register_manifest(
        Arc::clone(&chain_id),
        queue,
        state,
        telemetry,
        transaction,
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::ACCEPTED);
    let bytes = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    let expected_digest = hex::encode(manifest.digest().unwrap().as_bytes());
    assert_eq!(
        v.get("manifest_digest_hex")
            .and_then(norito::json::Value::as_str),
        Some(expected_digest.as_str())
    );
    assert_eq!(
        v.get("tx_hash_hex").and_then(norito::json::Value::as_str),
        Some(expected_tx_hash.as_str())
    );
    assert_eq!(
        v.get("status").and_then(norito::json::Value::as_str),
        Some("submitted")
    );
    assert_eq!(v.as_object().map(|object| object.len()), Some(3));
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn register_manifest_handler_rejects_legacy_encoded_manifest_payload() {
    let manifest = default_manifest();
    let legacy_manifest_bytes = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&manifest).unwrap()
    };
    let (chain_id, queue, state, telemetry) = handler_context(|_| {});
    let transaction = transaction_from_instructions(
        chain_id.as_ref(),
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RegisterPinManifest::new(
                legacy_manifest_bytes,
                5,
                None,
                None,
            ),
        )],
    );
    let err = match handle_post_sorafs_register_manifest(
        Arc::clone(&chain_id),
        queue,
        state,
        telemetry,
        transaction,
    )
    .await
    {
        Ok(_) => panic!("legacy manifest layout must fail closed"),
        Err(err) => err,
    };
    assert_eq!(
        app_validation_error(err).0,
        "sorafs_pin_manifest_payload_decode_failed"
    );
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn register_manifest_handler_rejects_empty_manifest_payload_before_decode() {
    let (chain_id, queue, state, telemetry) = handler_context(|_| {});
    let transaction = transaction_from_instructions(
        chain_id.as_ref(),
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RegisterPinManifest::new(Vec::new(), 5, None, None),
        )],
    );
    let err = match handle_post_sorafs_register_manifest(
        Arc::clone(&chain_id),
        queue,
        state,
        telemetry,
        transaction,
    )
    .await
    {
        Ok(_) => panic!("empty manifest payload must fail before decode"),
        Err(err) => err,
    };
    let (code, message) = app_validation_error(err);
    assert_eq!(code, "sorafs_pin_manifest_payload_size_invalid");
    assert!(message.contains("manifest_payload must contain"));
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn register_manifest_handler_rejects_manifest_payload_without_required_council_signature() {
    let mut manifest = default_manifest();
    manifest.governance.council_signatures.clear();
    let (chain_id, queue, state, telemetry) = handler_context(|state| {
        state.gov.sorafs_pin_policy.require_council_signatures = true;
    });
    let transaction = transaction_from_manifest(chain_id.as_ref(), &manifest);
    let err = match handle_post_sorafs_register_manifest(
        Arc::clone(&chain_id),
        queue,
        state,
        telemetry,
        transaction,
    )
    .await
    {
        Ok(_) => panic!("manifest payload without council signatures must fail"),
        Err(err) => err,
    };
    let (code, message) = app_validation_error(err);
    assert_eq!(code, "sorafs_pin_manifest_payload_invalid");
    assert!(message.contains("manifest must include at least one council signature"));
}
#[test]
fn register_manifest_rejects_oversized_manifest_before_decode() {
    let payload = vec![0; sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES + 1];
    let err = decode_sorafs_pin_manifest_bytes(
        payload.as_slice(),
        &ManifestPinPolicyConstraints::default(),
    )
    .unwrap_err();
    let (code, message) = app_validation_error(err);
    assert_eq!(code, "sorafs_pin_manifest_payload_size_invalid");
    assert!(message.contains("manifest_payload must contain"));
}
#[test]
fn register_manifest_rejects_zero_successor_digest() {
    let chain_id: dm::ChainId = "chain".parse().unwrap();
    let instruction = iroha_data_model::isi::sorafs::RegisterPinManifest::new(
        default_manifest().encode().unwrap(),
        5,
        None,
        Some(iroha_data_model::sorafs::pin_registry::ManifestDigest::new(
            [0; 32],
        )),
    );
    let transaction =
        transaction_from_instructions(&chain_id, [dm::InstructionBox::from(instruction)]);
    let err = validate_sorafs_pin_register_transaction(&chain_id, &transaction).unwrap_err();
    assert_eq!(
        app_validation_error(err).0,
        "sorafs_pin_successor_digest_invalid"
    );
}
#[test]
fn register_manifest_alias_is_bounded() {
    let valid = iroha_data_model::sorafs::pin_registry::ManifestAliasBinding {
        namespace: "sora".into(),
        name: "docs".into(),
        proof: b"proof".to_vec(),
    };
    validate_sorafs_pin_alias_binding(&valid).unwrap();
    let mut invalid_segment = valid.clone();
    invalid_segment.namespace = "Sora".into();
    assert_eq!(
        app_validation_error(validate_sorafs_pin_alias_binding(&invalid_segment).unwrap_err()).0,
        "sorafs_pin_alias_segment_invalid"
    );
    let mut empty_proof = valid.clone();
    empty_proof.proof.clear();
    assert_eq!(
        app_validation_error(validate_sorafs_pin_alias_binding(&empty_proof).unwrap_err()).0,
        "sorafs_pin_alias_proof_size_invalid"
    );
    let mut oversized_proof = valid;
    oversized_proof.proof = vec![0; SORAFS_PIN_ALIAS_PROOF_MAX_BYTES + 1];
    assert_eq!(
        app_validation_error(validate_sorafs_pin_alias_binding(&oversized_proof).unwrap_err()).0,
        "sorafs_pin_alias_proof_size_invalid"
    );
}
#[test]
fn register_manifest_requires_one_signed_native_instruction() {
    let chain_id: dm::ChainId = "chain".parse().unwrap();
    let register = instruction_from_manifest(&default_manifest());
    let empty = transaction_from_instructions(&chain_id, []);
    assert_eq!(
        app_validation_error(
            validate_sorafs_pin_register_transaction(&chain_id, &empty).unwrap_err()
        )
        .0,
        "sorafs_pin_transaction_instruction_count_invalid"
    );
    let two = transaction_from_instructions(
        &chain_id,
        [
            dm::InstructionBox::from(register.clone()),
            dm::InstructionBox::from(register),
        ],
    );
    assert_eq!(
        app_validation_error(
            validate_sorafs_pin_register_transaction(&chain_id, &two).unwrap_err()
        )
        .0,
        "sorafs_pin_transaction_instruction_count_invalid"
    );
    let wrong = transaction_from_instructions(
        &chain_id,
        [dm::InstructionBox::from(dm::Log::new(
            dm::Level::INFO,
            "not a pin registration".to_owned(),
        ))],
    );
    assert_eq!(
        app_validation_error(
            validate_sorafs_pin_register_transaction(&chain_id, &wrong).unwrap_err()
        )
        .0,
        "sorafs_pin_transaction_instruction_invalid"
    );
}
#[test]
fn register_manifest_requires_matching_chain_and_valid_signature() {
    let chain_id: dm::ChainId = "chain".parse().unwrap();
    let other_chain: dm::ChainId = "other".parse().unwrap();
    let transaction = transaction_from_manifest(&chain_id, &default_manifest());
    assert_eq!(
        app_validation_error(
            validate_sorafs_pin_register_transaction(&other_chain, &transaction).unwrap_err()
        )
        .0,
        "sorafs_pin_transaction_chain_mismatch"
    );
    let other_key = checked_pin_keypair(0x79);
    let tampered = transaction.with_authority(dm::AccountId::new(other_key.public_key().clone()));
    assert_eq!(
        app_validation_error(
            validate_sorafs_pin_register_transaction(&chain_id, &tampered).unwrap_err()
        )
        .0,
        "sorafs_pin_transaction_signature_invalid"
    );
}
#[tokio::test]
async fn register_manifest_accepts_alias_binding() {
    use crate::mk_app_state_for_tests;
    let app = mk_app_state_for_tests();
    let chain_id = Arc::clone(&app.chain_id);
    let queue = Arc::clone(&app.queue);
    let state = Arc::clone(&app.state);
    let manifest = default_manifest();
    let proof_bytes = b"alias-proof";
    let transaction = transaction_from_instructions(
        chain_id.as_ref(),
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RegisterPinManifest::new(
                manifest.encode().unwrap(),
                5,
                Some(
                    iroha_data_model::sorafs::pin_registry::ManifestAliasBinding {
                        namespace: "sora".into(),
                        name: "docs".into(),
                        proof: proof_bytes.to_vec(),
                    },
                ),
                None,
            ),
        )],
    );
    #[cfg(feature = "telemetry")]
    let telemetry = app.telemetry.clone();
    #[cfg(not(feature = "telemetry"))]
    let telemetry = app.telemetry.clone();
    let resp = handle_post_sorafs_register_manifest(
        Arc::clone(&chain_id),
        queue,
        state,
        telemetry,
        transaction,
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    let alias = v.get("alias").and_then(|value| value.as_object()).unwrap();
    assert_eq!(
        alias.get("namespace").and_then(norito::json::Value::as_str),
        Some("sora")
    );
    assert_eq!(
        alias.get("name").and_then(norito::json::Value::as_str),
        Some("docs")
    );
    let expected_proof_b64 =
        base64::engine::general_purpose::STANDARD.encode(proof_bytes.as_slice());
    assert_eq!(
        alias
            .get("proof_base64")
            .and_then(norito::json::Value::as_str),
        Some(expected_proof_b64.as_str())
    );
}
