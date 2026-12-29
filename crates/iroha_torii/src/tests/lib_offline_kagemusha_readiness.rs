use std::{
    collections::BTreeMap,
    num::{NonZeroU64, NonZeroUsize},
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    ChainId,
    asset::AssetDefinitionId,
    block::BlockHeader,
    prelude::{AccountId, Quantity, Registrable},
};

use super::{
    PUBLIC_TAIRA_CHAIN_ID, encode_offline_readiness_representation,
    ensure_mandatory_offline_configuration, ensure_mandatory_offline_configuration_for_chain,
    ensure_mandatory_offline_staged_genesis_readiness, ensure_mandatory_offline_startup_readiness,
    ensure_offline_asset_runtime_configuration,
    ensure_offline_readiness_verifier_roles_are_distinct, mandatory_offline_asset_enabled,
    mandatory_offline_escrow_bindings_after_replay, mandatory_offline_metadata_escrow_bindings,
    mandatory_offline_probe_status, mandatory_offline_staged_genesis_evaluation_height,
    offline_asset_set_is_ready, offline_kagemusha_asset_transfer_verifier_record,
    offline_kagemusha_readiness_capability_flags, offline_kagemusha_readiness_verifier_record,
    offline_kagemusha_recursive_v4_evaluation_from_resolution, offline_readiness_blocker,
    offline_redeem_body_limit, offline_service_is_mandatory, offline_top_up_body_limit,
    strong_etag_for_representation,
};

fn kagemusha_commands(seed: u8) -> iroha_config::parameters::actual::ToriiKagemushaCommands {
    let key_pair =
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture command key");
    iroha_config::parameters::actual::ToriiKagemushaCommands {
        authority: AccountId::new(key_pair.public_key().clone()),
        key_pair,
        minimum_xor_balance: Quantity::from(1_u32),
        max_tx_value: Quantity::from(1_u32),
        operation_registry_max_entries: NonZeroUsize::new(1).expect("non-zero entries"),
        operation_registry_max_bytes: NonZeroUsize::new(
            iroha_config::parameters::defaults::torii::kagemusha_commands::
                OPERATION_REGISTRY_ACCOUNTED_BYTES_PER_ENTRY,
        )
        .expect("non-zero bytes"),
    }
}

#[test]
fn mandatory_health_and_readyz_status_fail_closed_with_http_503() {
    assert_eq!(
        mandatory_offline_probe_status(true, false),
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "both mandatory offline readiness probes must reject an offline-incomplete node",
    );
    assert_eq!(
        mandatory_offline_probe_status(true, true),
        axum::http::StatusCode::OK,
    );
    assert_eq!(
        mandatory_offline_probe_status(false, false),
        axum::http::StatusCode::OK,
        "an explicitly disabled optional service cannot fail node readiness",
    );
    let public_taira = ChainId::from(PUBLIC_TAIRA_CHAIN_ID);
    assert_eq!(
        mandatory_offline_probe_status(offline_service_is_mandatory(&public_taira, false), false,),
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "public Taira must remain fail-closed when local config disables offline cash",
    );
}

#[tokio::test]
async fn optional_unconfigured_offline_support_does_not_block_readyz_or_livez() {
    let app = super::mk_app_state_for_tests();
    let readiness = super::handler_readyz(axum::extract::State(app)).await;
    assert_eq!(readiness.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(readiness.into_body(), usize::MAX)
        .await
        .expect("readiness body");
    let payload: norito::json::Value =
        norito::json::from_slice(&body).expect("decode readiness body");
    assert_eq!(
        payload
            .get("cash_handoff_capability")
            .and_then(norito::json::Value::as_str),
        Some("cash_handoff_v1")
    );
    assert_eq!(
        payload
            .get("required_bridge_abi_version")
            .and_then(norito::json::Value::as_u64),
        Some(21)
    );
    assert_eq!(
        payload.get("ready").and_then(norito::json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        payload
            .get("mandatory")
            .and_then(norito::json::Value::as_bool),
        Some(false)
    );

    let liveness = axum::response::IntoResponse::into_response(super::handler_livez().await);
    assert_eq!(liveness.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(liveness.into_body(), usize::MAX)
        .await
        .expect("liveness body");
    assert_eq!(&body[..], b"Alive");
}

#[test]
fn taira_capability_with_no_opted_in_assets_is_ready() {
    assert!(offline_asset_set_is_ready(&[], &[]));
    assert!(!offline_asset_set_is_ready(
        &[offline_readiness_blocker(
            "offline_asset_invalid",
            "an opted-in asset failed validation",
        )],
        &[],
    ));
}

#[test]
fn offline_configuration_scopes_full_readiness_to_opted_in_assets() {
    let mut offline = iroha_config::parameters::actual::Offline {
        enabled: true,
        ..iroha_config::parameters::actual::Offline::default()
    };
    ensure_mandatory_offline_configuration(&offline, None)
        .expect("enabled support with no opted-in assets is valid");

    offline.escrow_required = false;
    let error = ensure_mandatory_offline_configuration(&offline, None)
        .expect_err("an explicit escrow opt-out remains invalid");
    assert!(error.contains("escrow_required must be true"));

    offline.escrow_required = true;
    let asset_definition_id = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("wonderland", "universal")
            .expect("fixture asset domain"),
        "xor".parse().expect("fixture asset name"),
    );
    let escrow_account_id = iroha_test_samples::ALICE_ID.clone();
    offline
        .escrow_accounts
        .insert(asset_definition_id, escrow_account_id);
    let error = ensure_mandatory_offline_configuration(&offline, None)
        .expect_err("an opted-in asset requires release material");
    assert!(error.contains("offline-enabled assets require"));

    offline.kagemusha_release_policy_path = Some("release-policy.norito".into());
    offline.kagemusha_artifact_dir = Some("artifacts".into());
    let error = ensure_mandatory_offline_configuration(&offline, None)
        .expect_err("an opted-in asset requires issuer command authority");
    assert!(error.contains("require torii.kagemusha_commands"));
}

#[test]
fn metadata_only_opt_in_requires_complete_runtime_configuration() {
    let asset_definition_id = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("metadata", "universal")
            .expect("metadata-only asset domain"),
        "cash".parse().expect("metadata-only asset name"),
    );
    let mut metadata = iroha_data_model::metadata::Metadata::default();
    metadata.insert(
        iroha_data_model::offline::OFFLINE_ASSET_ENABLED_METADATA_KEY
            .parse()
            .expect("offline metadata key"),
        iroha_primitives::json::Json::new(true),
    );
    assert!(
        mandatory_offline_asset_enabled(&asset_definition_id, &metadata)
            .expect("boolean metadata opt-in is valid")
    );

    let metadata_derived =
        BTreeMap::from([(asset_definition_id, iroha_test_samples::ALICE_ID.clone())]);
    let effective = mandatory_offline_escrow_bindings_after_replay(
        &BTreeMap::new(),
        &BTreeMap::new(),
        &metadata_derived,
    )
    .expect("current metadata alone opts the asset into readiness");
    assert_eq!(effective, metadata_derived);

    let mut offline = iroha_config::parameters::actual::Offline {
        enabled: true,
        ..iroha_config::parameters::actual::Offline::default()
    };
    ensure_mandatory_offline_configuration(&offline, None)
        .expect("pre-replay configuration cannot invent metadata scope");
    let error = ensure_offline_asset_runtime_configuration(&offline, None, true)
        .expect_err("metadata-only scope still requires authenticated release material");
    assert!(error.contains("release policy and artifact directory"));

    offline.kagemusha_release_policy_path = Some("release-policy.norito".into());
    offline.kagemusha_artifact_dir = Some("release-artifacts".into());
    let error = ensure_offline_asset_runtime_configuration(&offline, None, true)
        .expect_err("metadata-only scope still requires command authority");
    assert!(error.contains("require torii.kagemusha_commands"));
}

#[test]
fn mixed_dataspaces_scope_offline_readiness_to_opted_in_asset() {
    let authority = iroha_test_samples::ALICE_ID.clone();
    let offline_domain = iroha_data_model::domain::DomainId::try_new("wallet", "cash")
        .expect("offline dataspace domain");
    let nevo_domain = iroha_data_model::domain::DomainId::try_new("supplier", "nevo")
        .expect("NEVO dataspace domain");
    let offline_asset = AssetDefinitionId::new(
        offline_domain.clone(),
        "shekel".parse().expect("offline asset name"),
    );
    let nevo_asset = AssetDefinitionId::new(
        nevo_domain.clone(),
        "invoice".parse().expect("NEVO asset name"),
    );
    let mut offline_metadata = iroha_data_model::metadata::Metadata::default();
    offline_metadata.insert(
        iroha_data_model::offline::OFFLINE_ASSET_ENABLED_METADATA_KEY
            .parse()
            .expect("offline metadata key"),
        iroha_primitives::json::Json::new(true),
    );
    let world = iroha_core::state::World::with(
        [
            iroha_data_model::domain::Domain::new(offline_domain).build(&authority),
            iroha_data_model::domain::Domain::new(nevo_domain).build(&authority),
        ],
        [iroha_data_model::account::Account::new(authority.clone()).build(&authority)],
        [
            iroha_data_model::asset::AssetDefinition::numeric(offline_asset.clone())
                .with_metadata(offline_metadata)
                .build(&authority),
            iroha_data_model::asset::AssetDefinition::numeric(nevo_asset.clone()).build(&authority),
        ],
    );
    let chain_id = ChainId::from("taira");
    let world_view = world.view();

    let bindings = mandatory_offline_metadata_escrow_bindings(&world_view, &chain_id)
        .expect("mixed-dataspace offline scope is valid");

    assert_eq!(bindings.len(), 1);
    assert_eq!(
        bindings.get(&offline_asset),
        Some(&iroha_data_model::offline::offline_escrow_account_id(
            &chain_id,
            &offline_asset,
        ))
    );
    assert!(
        !bindings.contains_key(&nevo_asset),
        "an unrelated NEVO asset must not inherit Taira offline readiness"
    );
}

#[test]
fn disabled_offline_profile_ignores_stale_runtime_values_and_commands() {
    let mut offline = iroha_config::parameters::actual::Offline {
        enabled: false,
        escrow_required: false,
        kagemusha_release_policy_path: Some("stale-release-policy.norito".into()),
        kagemusha_artifact_dir: Some("stale-release-artifacts".into()),
        kagemusha_catalog_qualification_seal_path: Some("stale-seal.norito".into()),
        kagemusha_max_decoded_bytes: 0,
        ..iroha_config::parameters::actual::Offline::default()
    };

    let asset_definition_id = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("boi", "is").expect("fixture asset domain"),
        "ds".parse().expect("fixture asset name"),
    );
    offline
        .escrow_accounts
        .insert(asset_definition_id, iroha_test_samples::ALICE_ID.clone());
    let command_config = kagemusha_commands(0x62);

    ensure_mandatory_offline_configuration(&offline, Some(&command_config))
        .expect("disabled profiles ignore dormant offline-only runtime settings");
    let chain_id = ChainId::from("nevo-local-development");
    let app = super::mk_app_state_for_tests();
    ensure_mandatory_offline_startup_readiness(
        app.state.as_ref(),
        &chain_id,
        &offline,
        Some(&command_config),
        "xor#sora",
    )
    .expect("disabled optional offline cash cannot block NEVO readiness");
    assert!(!offline_service_is_mandatory(&chain_id, offline.enabled));
    assert_eq!(
        mandatory_offline_probe_status(false, false),
        axum::http::StatusCode::OK
    );
}

#[test]
fn public_taira_profile_rejects_disabled_offline_service() {
    let offline = iroha_config::parameters::actual::Offline {
        enabled: false,
        ..iroha_config::parameters::actual::Offline::default()
    };
    for chain_id in [PUBLIC_TAIRA_CHAIN_ID, "iroha3-taira", "taira"] {
        let chain_id = ChainId::from(chain_id);
        let error = ensure_mandatory_offline_configuration_for_chain(&chain_id, &offline, None)
            .expect_err("public Taira must not start with offline cash disabled");
        assert!(
            error.contains("requires settlement.offline.enabled=true"),
            "unexpected Taira profile rejection: {error}"
        );

        ensure_mandatory_offline_configuration_for_chain(
            &chain_id,
            &iroha_config::parameters::actual::Offline {
                enabled: true,
                ..iroha_config::parameters::actual::Offline::default()
            },
            None,
        )
        .expect("Taira capability support does not fabricate an offline asset");
    }

    ensure_mandatory_offline_configuration_for_chain(
        &ChainId::from("generic-offline-optional-chain"),
        &offline,
        None,
    )
    .expect("non-Taira profiles may disable local offline service surfaces");
}

#[test]
fn mandatory_offline_startup_uses_the_exact_current_active_escrow_catalog() {
    let empty = mandatory_offline_escrow_bindings_after_replay(
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .expect("a dataspace with no opted-in offline assets is valid");
    assert!(empty.is_empty());

    let configured_asset = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("boi", "is").expect("configured asset domain"),
        "ds".parse().expect("configured asset name"),
    );
    let replay_added_asset = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("leumi", "is")
            .expect("replay-added asset domain"),
        "ds".parse().expect("replay-added asset name"),
    );
    let configured_account = iroha_test_samples::ALICE_ID.clone();
    let replay_added_account = iroha_test_samples::BOB_ID.clone();
    let conflicting_account = iroha_test_samples::CARPENTER_ID.clone();

    let configured = BTreeMap::from([(configured_asset.clone(), configured_account.clone())]);
    let replayed = BTreeMap::from([(configured_asset.clone(), configured_account.clone())]);
    let metadata_derived = BTreeMap::from([(replay_added_asset.clone(), replay_added_account)]);
    let selected =
        mandatory_offline_escrow_bindings_after_replay(&configured, &replayed, &metadata_derived)
            .expect("an exact configured binding plus replayed-world metadata is valid");
    assert_eq!(selected.len(), 2);
    assert!(selected.contains_key(&replay_added_asset));

    let wrong_metadata_binding = BTreeMap::from([
        (configured_asset.clone(), configured_account),
        (replay_added_asset.clone(), conflicting_account.clone()),
    ]);
    let error = mandatory_offline_escrow_bindings_after_replay(
        &configured,
        &wrong_metadata_binding,
        &metadata_derived,
    )
    .expect_err("metadata-derived escrow must reject a conflicting runtime binding");
    assert!(
        error.contains("Kura replay selected"),
        "unexpected error: {error}"
    );

    let configured_metadata_conflict = BTreeMap::from([
        (
            configured_asset.clone(),
            iroha_test_samples::ALICE_ID.clone(),
        ),
        (replay_added_asset, conflicting_account.clone()),
    ]);
    let error = mandatory_offline_escrow_bindings_after_replay(
        &configured_metadata_conflict,
        &BTreeMap::new(),
        &metadata_derived,
    )
    .expect_err("configured and current metadata bindings must not disagree");
    assert!(
        error.contains("deterministically requires escrow account")
            && error.contains("configured settlement selected"),
        "unexpected error: {error}"
    );

    let conflicting = BTreeMap::from([(configured_asset, conflicting_account)]);
    let error =
        mandatory_offline_escrow_bindings_after_replay(&configured, &conflicting, &BTreeMap::new())
            .expect_err("Kura replay must not silently replace an operator-reviewed binding");
    assert!(
        error.contains("Kura replay selected"),
        "unexpected error: {error}"
    );
}

#[test]
fn inactive_replay_only_binding_is_excluded_from_effective_scope() {
    let stale_asset = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("stale", "universal")
            .expect("stale asset domain"),
        "cash".parse().expect("stale asset name"),
    );
    let replayed = BTreeMap::from([(stale_asset, iroha_test_samples::ALICE_ID.clone())]);
    let effective = mandatory_offline_escrow_bindings_after_replay(
        &BTreeMap::new(),
        &replayed,
        &BTreeMap::new(),
    )
    .expect("replay-only stale bindings are not active conflicts");
    assert!(effective.is_empty());
}

#[test]
fn taira_empty_offline_scope_does_not_require_committed_block() {
    let app = super::mk_app_state_for_tests();
    let chain_id = ChainId::from("taira");
    let offline = iroha_config::parameters::actual::Offline {
        enabled: true,
        ..iroha_config::parameters::actual::Offline::default()
    };

    ensure_mandatory_offline_startup_readiness(
        app.state.as_ref(),
        &chain_id,
        &offline,
        None,
        "xor#sora",
    )
    .expect("an empty Taira opt-in scope is ready before the first commit");

    let genesis_header = BlockHeader::new(
        NonZeroU64::new(1).expect("height one"),
        None,
        None,
        None,
        0,
        0,
    );
    let state_block = app.state.block(genesis_header);
    ensure_mandatory_offline_staged_genesis_readiness(
        &state_block,
        genesis_header,
        &chain_id,
        &offline,
        None,
        "xor#sora",
    )
    .expect("an empty staged Taira opt-in scope needs no fabricated asset runtime");
}

#[test]
fn staged_genesis_and_restart_use_one_complete_offline_validator() {
    assert_eq!(
        mandatory_offline_staged_genesis_evaluation_height(1)
            .expect("height-one genesis has an eligible successor"),
        2,
        "the activation ISI is future-only, so staged readiness must evaluate height two",
    );
    assert!(
        mandatory_offline_staged_genesis_evaluation_height(2).is_err(),
        "the staged path must never relabel a later block as genesis",
    );

    let chain_id = ChainId::from("chain");
    let app = super::mk_app_state_for_tests();
    let asset_definition_id = AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("offline", "universal")
            .expect("fixture asset domain"),
        "cash".parse().expect("fixture asset name"),
    );
    let mut offline = iroha_config::parameters::actual::Offline {
        enabled: true,
        ..iroha_config::parameters::actual::Offline::default()
    };
    offline
        .escrow_accounts
        .insert(asset_definition_id, iroha_test_samples::ALICE_ID.clone());
    offline.kagemusha_release_policy_path = Some("release-policy.norito".into());
    offline.kagemusha_artifact_dir = Some("release-artifacts".into());

    let command_config = kagemusha_commands(0x63);

    let restart_error = ensure_mandatory_offline_startup_readiness(
        app.state.as_ref(),
        &chain_id,
        &offline,
        Some(&command_config),
        "xor#sora",
    )
    .expect_err("an empty replayed state has no committed observation");
    assert_eq!(
        restart_error,
        "offline readiness requires a committed block"
    );

    let genesis_header = BlockHeader::new(
        NonZeroU64::new(1).expect("height one"),
        None,
        None,
        None,
        0,
        0,
    );
    let state_block = app.state.block(genesis_header);
    let staged_error = ensure_mandatory_offline_staged_genesis_readiness(
        &state_block,
        genesis_header,
        &chain_id,
        &offline,
        Some(&command_config),
        "xor#sora",
    )
    .expect_err("the staged view must reach the complete offline validator");
    assert_eq!(
        staged_error,
        "no active authenticated ABI-21/V4 Kagemusha Eq/Ep release is installed"
    );
}

#[test]
fn readiness_authenticates_exact_release_without_global_backend_flag() {
    let source = include_str!("../lib.rs");
    let readiness_start = source
        .find("fn offline_kagemusha_readiness_snapshot")
        .expect("offline readiness snapshot");
    let tests_start = source
        .find("mod offline_kagemusha_readiness_tests")
        .expect("offline readiness tests");
    let readiness_implementation = &source[readiness_start..tests_start];
    assert!(
        !readiness_implementation.contains("KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE"),
        "readiness must authenticate a concrete release instead of treating compile capability as runtime readiness",
    );
    assert!(readiness_implementation.contains("offline_kagemusha_readiness_capability_flags"));
}

#[test]
fn recursive_capabilities_survive_unrelated_readiness_blockers() {
    let blockers = vec![offline_readiness_blocker(
        "issuer_unavailable",
        "The offline command issuer is unavailable.",
    )];
    assert_eq!(
        offline_kagemusha_readiness_capability_flags(true, true, true, true, &blockers),
        (true, true, false),
        "an unrelated issuer blocker must not erase authenticated backend or lineage facts",
    );
    assert_eq!(
        offline_kagemusha_readiness_capability_flags(true, true, true, true, &[]),
        (true, true, true),
    );

    let lineage_blockers = vec![
        offline_readiness_blocker("proof_backend_unavailable", "unavailable"),
        offline_readiness_blocker("recursive_lineage_unavailable", "unavailable"),
    ];
    assert_eq!(
        offline_kagemusha_readiness_capability_flags(false, true, true, true, &lineage_blockers,),
        (false, false, false),
    );
}

#[test]
fn offline_command_body_limits_are_protocol_specific_and_never_raise_the_tx_cap() {
    let top_up_max =
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_TOPUP_REQUEST_MAX_BYTES_V4;
    let redeem_max =
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4;

    assert_eq!(offline_top_up_body_limit(1), 1);
    assert_eq!(offline_top_up_body_limit(top_up_max), top_up_max);
    assert_eq!(offline_top_up_body_limit(usize::MAX), top_up_max);
    assert_eq!(offline_redeem_body_limit(1), 1);
    assert_eq!(offline_redeem_body_limit(redeem_max), redeem_max);
    assert_eq!(offline_redeem_body_limit(usize::MAX), redeem_max);
}

fn projected_verifier(
    role: &str,
    circuit_id: &str,
    commitment_byte: u8,
    schema_byte: u8,
) -> iroha_torii_shared::offline_api::OfflineActiveTransferVerifier {
    iroha_torii_shared::offline_api::OfflineActiveTransferVerifier {
        id: iroha_torii_shared::offline_api::OfflineVerifierId {
            backend: "halo2/ipa".to_owned(),
            name: role.to_owned(),
        },
        version: 1,
        circuit_id: circuit_id.to_owned(),
        commitment: hex::encode([commitment_byte; 32]),
        public_inputs_schema_hash: hex::encode([schema_byte; 32]),
        max_proof_bytes: 4096,
        activation_height: 1,
        withdrawal_height: None,
    }
}

fn transfer_verifier_state(
    record_version: u32,
    indexed_version: u32,
    max_proof_bytes: u32,
    activation_height: Option<u64>,
    withdrawal_height: Option<u64>,
) -> iroha_core::state::State {
    use iroha_data_model::{
        confidential::ConfidentialStatus,
        proof::{VerifyingKeyBox, VerifyingKeyId, VerifyingKeyRecord},
        zk::BackendTag,
    };

    let circuit_id = iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID;
    let id = VerifyingKeyId::new(
        "halo2/ipa",
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
    );
    let verifier_key = VerifyingKeyBox::new("halo2/ipa".into(), vec![0x44; 64]);
    let commitment = iroha_core::zk::hash_vk(&verifier_key);
    let public_inputs_schema_hash: [u8; 32] = iroha_crypto::Hash::new(
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
    )
    .into();
    let mut record = VerifyingKeyRecord::new_with_owner(
        record_version,
        circuit_id,
        Some("offline-cash".to_owned()),
        iroha_core::zk::KAGEMUSHA_VERIFIER_NAMESPACE,
        BackendTag::Halo2IpaPasta,
        "pallas",
        public_inputs_schema_hash,
        commitment,
    );
    record.status = ConfidentialStatus::Active;
    record.activation_height = activation_height;
    record.withdraw_height = withdrawal_height;
    record.vk_len = u32::try_from(verifier_key.bytes.len()).expect("fixture key length fits");
    record.key = Some(verifier_key);
    record.max_proof_bytes = max_proof_bytes;

    let world = iroha_core::state::World::new();
    let mut block = world.block();
    block
        .verifying_keys_mut_for_testing()
        .insert(id.clone(), record);
    block
        .verifying_keys_by_circuit_mut_for_testing()
        .insert((circuit_id.to_owned(), indexed_version), id);
    block.commit();
    iroha_core::state::State::new_for_testing(
        world,
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    )
}

fn readiness_transfer_verifier_record(
    world: &impl iroha_core::state::WorldReadOnly,
    block_height: u64,
) -> Result<Option<iroha_torii_shared::offline_api::OfflineActiveTransferVerifier>, super::Error> {
    offline_kagemusha_readiness_verifier_record(
        world,
        block_height,
        iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
        "pallas",
        iroha_crypto::Hash::new(
            iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        )
        .into(),
        iroha_core::zk::confidential_v2::CONFIDENTIAL_V2_MAX_PROOF_BYTES,
    )
}

fn resolved_recursive_v4(
    proof_backend_error: Option<&str>,
) -> iroha_core::smartcontracts::isi::offline::KagemushaRecursiveReadinessV4 {
    use iroha_core::smartcontracts::isi::offline::{
        KagemushaAuthenticatedArtifactSetReadinessV4, KagemushaRecursiveReadinessV4,
        KagemushaRecursiveVerifierReadinessV4,
    };
    use iroha_data_model::proof::VerifyingKeyId;

    let verifier =
        |name: &str, circuit_id: &str, commitment, schema| KagemushaRecursiveVerifierReadinessV4 {
            id: VerifyingKeyId::new("halo2/ipa", name),
            version: 4,
            circuit_id: circuit_id.to_owned(),
            commitment: [commitment; 32],
            public_inputs_schema_hash: [schema; 32],
            max_proof_bytes: 65_536,
            activation_height: 40,
            withdrawal_height: Some(80),
        };
    KagemushaRecursiveReadinessV4 {
        step_eq: verifier(
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
            0x14,
            0x24,
        ),
        step_ep: verifier(
            iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
            0x15,
            0x25,
        ),
        artifact_set: KagemushaAuthenticatedArtifactSetReadinessV4 {
            generation: "release-v4".to_owned(),
            manifest_sha256: [0x56; 32],
            release_policy_sha256: [0x67; 32],
            release_attestation_sha256: [0x78; 32],
            activation_height: 40,
            withdrawal_height: 80,
            max_proof_bytes: 65_536,
            asset_scale: 9,
        },
        proof_backend_error: proof_backend_error.map(str::to_owned),
    }
}

#[test]
fn readiness_blockers_have_stable_codes() {
    let blocker = offline_readiness_blocker("proof_backend_unavailable", "unavailable");
    assert_eq!(blocker.code, "proof_backend_unavailable");
    assert_eq!(blocker.message, "unavailable");
}

#[test]
fn readiness_projects_exact_abi21_five_role_registry_and_artifact_set() {
    let transfer = projected_verifier("transfer", "transfer-circuit", 0x11, 0x21);
    let topup = projected_verifier("topup", "topup-circuit", 0x12, 0x22);
    let unshield = projected_verifier("unshield", "unshield-circuit", 0x13, 0x23);
    let recursive = offline_kagemusha_recursive_v4_evaluation_from_resolution(Ok(Some(
        resolved_recursive_v4(None),
    )));

    assert!(recursive.proof_backend_available);
    assert!(recursive.blockers.is_empty());
    let step_eq = recursive.step_eq.expect("authenticated Eq projection");
    let step_ep = recursive.step_ep.expect("authenticated Ep projection");
    ensure_offline_readiness_verifier_roles_are_distinct([
        ("transfer", Some(&transfer)),
        ("topup", Some(&topup)),
        ("unshield", Some(&unshield)),
        ("step_eq", Some(&step_eq)),
        ("step_ep", Some(&step_ep)),
    ])
    .expect("the exact ABI-21 readiness projection has five distinct roles");
    let artifact_set = recursive.artifact_set.expect("authenticated artifact set");
    assert_eq!(artifact_set.generation, "release-v4");
    assert_eq!(artifact_set.manifest_sha256, "56".repeat(32));
    assert_eq!(artifact_set.release_policy_sha256, "67".repeat(32));
    assert_eq!(artifact_set.release_attestation_sha256, "78".repeat(32));
    assert_eq!(artifact_set.asset_scale, 9);

    let payload = iroha_torii_shared::offline_api::OfflineReadiness {
        cash_handoff_capability: iroha_data_model::offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1
            .to_owned(),
        required_bridge_abi_version:
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        max_hops: iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        asset_definition_id: "xor#wonderland".to_owned(),
        asset_scale: Some(9),
        evaluated_block_height: 40,
        evaluated_block_hash: "ab".repeat(32),
        active_transfer_verifier: Some(transfer),
        active_topup_shield_verifier: Some(topup),
        active_unshield_verifier: Some(unshield),
        active_recursive_step_eq_verifier: Some(step_eq),
        active_recursive_step_ep_verifier: Some(step_ep),
        artifact_set: Some(artifact_set),
        proof_backend_available: true,
        recursive_lineage_supported: true,
        ready: true,
        blockers: Vec::new(),
    };
    let json = norito::json::to_vec(&payload).expect("encode ABI-21 readiness JSON");
    let decoded: iroha_torii_shared::offline_api::OfflineReadiness =
        norito::json::from_slice(&json).expect("decode ABI-21 readiness JSON");
    assert_eq!(decoded, payload);
}

#[test]
fn readiness_reports_unavailable_or_malformed_v4_registry_without_fallback() {
    for (label, resolution, first_code, message_fragment) in [
        (
            "unavailable",
            Ok(None),
            "recursive_v4_registry_unavailable",
            None,
        ),
        (
            "malformed",
            Err("release attestation digest mismatch".to_owned()),
            "recursive_v4_registry_malformed",
            Some("release attestation digest mismatch"),
        ),
    ] {
        let recursive = offline_kagemusha_recursive_v4_evaluation_from_resolution(resolution);
        assert!(recursive.step_eq.is_none(), "{label}");
        assert!(recursive.step_ep.is_none(), "{label}");
        assert!(recursive.artifact_set.is_none(), "{label}");
        assert!(!recursive.proof_backend_available, "{label}");
        assert_eq!(
            recursive
                .blockers
                .iter()
                .map(|blocker| blocker.code.as_str())
                .collect::<Vec<_>>(),
            [
                first_code,
                "recursive_step_eq_verifier_unavailable",
                "recursive_step_ep_verifier_unavailable",
                "proof_backend_unavailable",
                "recursive_lineage_unavailable",
            ],
            "{label}"
        );
        if let Some(fragment) = message_fragment {
            assert!(recursive.blockers[0].message.contains(fragment), "{label}");
        }
    }
}

#[test]
fn readiness_preserves_authenticated_v4_identity_when_backend_construction_fails() {
    let recursive = offline_kagemusha_recursive_v4_evaluation_from_resolution(Ok(Some(
        resolved_recursive_v4(Some("processed verifier key is malformed")),
    )));

    assert!(recursive.step_eq.is_some());
    assert!(recursive.step_ep.is_some());
    assert!(recursive.artifact_set.is_some());
    assert!(!recursive.proof_backend_available);
    assert_eq!(recursive.blockers.len(), 2);
    assert_eq!(recursive.blockers[0].code, "proof_backend_unavailable");
    assert_eq!(recursive.blockers[1].code, "recursive_lineage_unavailable");
    assert!(
        recursive.blockers[0]
            .message
            .contains("processed verifier key is malformed")
    );
}

#[test]
fn readiness_rejects_cross_role_id_commitment_and_schema_reuse() {
    let transfer = projected_verifier("transfer", "transfer-circuit", 0x11, 0x21);
    let topup = projected_verifier("topup", "topup-circuit", 0x12, 0x22);
    let unshield = projected_verifier("unshield", "unshield-circuit", 0x13, 0x23);
    let step_eq = projected_verifier("step-eq", "step-eq-circuit", 0x14, 0x24);
    let step_ep = projected_verifier("step-ep", "step-ep-circuit", 0x15, 0x25);

    ensure_offline_readiness_verifier_roles_are_distinct([
        ("transfer", Some(&transfer)),
        ("topup", Some(&topup)),
        ("unshield", Some(&unshield)),
        ("step_eq", Some(&step_eq)),
        ("step_ep", Some(&step_ep)),
    ])
    .expect("five distinct verifier roles are valid");

    let mut reused_id = step_ep.clone();
    reused_id.id = transfer.id.clone();
    let error = ensure_offline_readiness_verifier_roles_are_distinct([
        ("transfer", Some(&transfer)),
        ("topup", Some(&topup)),
        ("unshield", Some(&unshield)),
        ("step_eq", Some(&step_eq)),
        ("step_ep", Some(&reused_id)),
    ])
    .expect_err("cross-role verifier id reuse fails closed");
    assert!(format!("{error:?}").contains("registry id"));

    let mut reused_commitment = step_ep.clone();
    reused_commitment
        .commitment
        .clone_from(&transfer.commitment);
    let error = ensure_offline_readiness_verifier_roles_are_distinct([
        ("transfer", Some(&transfer)),
        ("topup", Some(&topup)),
        ("unshield", Some(&unshield)),
        ("step_eq", Some(&step_eq)),
        ("step_ep", Some(&reused_commitment)),
    ])
    .expect_err("cross-role verifier commitment reuse fails closed");
    assert!(format!("{error:?}").contains("key commitment"));

    let mut reused_schema = step_ep;
    reused_schema
        .public_inputs_schema_hash
        .clone_from(&transfer.public_inputs_schema_hash);
    let error = ensure_offline_readiness_verifier_roles_are_distinct([
        ("transfer", Some(&transfer)),
        ("topup", Some(&topup)),
        ("unshield", Some(&unshield)),
        ("step_eq", Some(&step_eq)),
        ("step_ep", Some(&reused_schema)),
    ])
    .expect_err("cross-role public-input schema reuse fails closed");
    assert!(format!("{error:?}").contains("public-input schema hash"));
}

#[test]
fn readiness_etag_hashes_the_exact_selected_representation() {
    let payload = iroha_torii_shared::offline_api::OfflineReadiness {
        cash_handoff_capability: iroha_data_model::offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1
            .to_owned(),
        required_bridge_abi_version: 21,
        max_hops: iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        asset_definition_id: "xor#wonderland".to_owned(),
        asset_scale: Some(9),
        evaluated_block_height: 7,
        evaluated_block_hash: "11".repeat(32),
        active_transfer_verifier: None,
        active_topup_shield_verifier: None,
        active_unshield_verifier: None,
        active_recursive_step_eq_verifier: None,
        active_recursive_step_ep_verifier: None,
        artifact_set: None,
        proof_backend_available: false,
        recursive_lineage_supported: false,
        ready: false,
        blockers: vec![
            offline_readiness_blocker(
                "transfer_verifier_unavailable",
                "The transfer verifier is unavailable.",
            ),
            offline_readiness_blocker(
                "topup_shield_verifier_unavailable",
                "The top-up shield verifier is unavailable.",
            ),
            offline_readiness_blocker(
                "unshield_verifier_unavailable",
                "The unshield verifier is unavailable.",
            ),
            offline_readiness_blocker(
                "recursive_v4_registry_unavailable",
                "The authenticated V4 registry is unavailable.",
            ),
            offline_readiness_blocker(
                "recursive_step_eq_verifier_unavailable",
                "The recursive StepEq verifier is unavailable.",
            ),
            offline_readiness_blocker(
                "recursive_step_ep_verifier_unavailable",
                "The recursive StepEp verifier is unavailable.",
            ),
            offline_readiness_blocker(
                "proof_backend_unavailable",
                "The proof backend is unavailable.",
            ),
            offline_readiness_blocker(
                "recursive_lineage_unavailable",
                "Recursive lineage is unavailable.",
            ),
        ],
    };
    let (json_content_type, json) =
        encode_offline_readiness_representation(&payload, crate::utils::ResponseFormat::Json)
            .expect("encode JSON");
    let (norito_content_type, norito) =
        encode_offline_readiness_representation(&payload, crate::utils::ResponseFormat::Norito)
            .expect("encode Norito");
    assert_eq!(json_content_type, "application/json");
    assert_eq!(norito_content_type, crate::utils::NORITO_MIME_TYPE);
    assert_ne!(json, norito);
    assert_ne!(
        strong_etag_for_representation(&json),
        strong_etag_for_representation(&norito)
    );

    let mut changed_json = json.clone();
    changed_json.push(b' ');
    assert_ne!(
        strong_etag_for_representation(&json),
        strong_etag_for_representation(&changed_json),
        "a strong validator must change whenever representation octets change"
    );
}

#[test]
fn readiness_exposes_the_exact_active_transfer_verifier_window() {
    let circuit_id = iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID;
    let state = transfer_verifier_state(7, 7, 4096, Some(5), Some(10));
    let view = state.view();

    let selected = readiness_transfer_verifier_record(&view.world, 9)
        .expect("evaluate transfer verifier")
        .expect("verifier is active before withdrawal");
    assert_eq!(selected.id.backend, "halo2/ipa");
    assert_eq!(
        selected.id.name,
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2
    );
    assert_eq!(selected.version, 7);
    assert_eq!(selected.circuit_id, circuit_id);
    let expected_key =
        iroha_data_model::proof::VerifyingKeyBox::new("halo2/ipa".into(), vec![0x44; 64]);
    assert_eq!(
        selected.commitment,
        hex::encode(iroha_core::zk::hash_vk(&expected_key))
    );
    assert_eq!(
        selected.public_inputs_schema_hash,
        hex::encode(<iroha_crypto::Hash as AsRef<
            [u8; iroha_crypto::Hash::LENGTH],
        >>::as_ref(&iroha_crypto::Hash::new(
            iroha_core::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        )),)
    );
    assert_eq!(selected.max_proof_bytes, 4096);
    assert_eq!(selected.activation_height, 5);
    assert_eq!(selected.withdrawal_height, Some(10));

    assert!(
        readiness_transfer_verifier_record(&view.world, 10)
            .expect("evaluate at the exclusive withdrawal bound")
            .is_none(),
        "the registry withdrawal height is exclusive"
    );
}

#[test]
fn readiness_does_not_substitute_a_global_verifier_for_the_asset_binding() {
    let state = transfer_verifier_state(7, 7, 4096, None, None);
    let view = state.view();
    let asset: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc"
        .parse()
        .expect("canonical asset definition id");

    assert!(
        offline_kagemusha_asset_transfer_verifier_record(&view.world, &asset, 9)
            .expect("evaluate asset-bound transfer verifier")
            .is_none(),
        "a globally active circuit is not the verifier selected by an unbound asset"
    );
}

#[test]
fn readiness_rejects_a_stale_verifier_index_version() {
    let state = transfer_verifier_state(7, 8, 4096, None, None);
    let view = state.view();

    let error = readiness_transfer_verifier_record(&view.world, 9)
        .expect_err("a stale index must fail closed instead of hiding the inconsistency");
    assert!(format!("{error:?}").contains("record version 7"));
}

#[test]
fn readiness_rejects_an_active_verifier_without_proof_metadata() {
    let state = transfer_verifier_state(7, 7, 0, None, None);
    let view = state.view();

    let error = readiness_transfer_verifier_record(&view.world, 9)
        .expect_err("an unusable active verifier record must fail closed");
    assert!(format!("{error:?}").contains("missing required proof metadata"));
}
