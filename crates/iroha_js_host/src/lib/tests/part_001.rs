#[test]
fn axt_touch_manifest_trims_drops_and_orders_unicode_paths() {
    let bmp_private_use = "\u{e000}/bmp-private-use";
    let astral = "\u{10000}/astral";
    let manifest = axt_touch_manifest(
        vec![
            String::new(),
            " \t\n".to_owned(),
            "\u{85}".to_owned(),
            "\u{3000}".to_owned(),
            format!(" {astral} "),
            bmp_private_use.to_owned(),
            astral.to_owned(),
        ],
        vec!["\u{2003}write/path\u{202f}".to_owned(), "\r\n".to_owned()],
    )
    .expect("canonical touch manifest");
    let decoded: TouchManifest =
        json::from_json(&manifest.manifest_json).expect("decode touch manifest JSON");

    assert_eq!(
        decoded.read,
        vec![bmp_private_use.to_owned(), astral.to_owned()]
    );
    assert_eq!(decoded.write, vec!["write/path".to_owned()]);
}

#[test]
fn axt_compute_binding_rejects_alternate_norito_layout() {
    let descriptor = AxtDescriptorBuilder::new()
        .dataspace(DataSpaceId::new(7))
        .touch(
            DataSpaceId::new(7),
            ["read/path".to_owned()],
            ["write/path".to_owned()],
        )
        .build()
        .expect("valid AXT descriptor");
    let canonical = {
        let _canonical =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::to_bytes(&descriptor).expect("encode canonical descriptor")
    };
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&descriptor).expect("encode alternate-layout descriptor")
    };
    assert_ne!(alternate, canonical);
    assert_eq!(
        decode_from_bytes::<AxtDescriptor>(&alternate)
            .expect("ordinary Norito accepts its advertised layout"),
        descriptor
    );

    let canonical_binding =
        axt_compute_binding(Buffer::from(canonical.clone())).expect("canonical descriptor");
    let error = match axt_compute_binding(Buffer::from(alternate)) {
        Ok(_) => panic!("alternate Norito layout must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.status, napi::Status::InvalidArg);
    assert!(error.reason.contains("canonical Norito V1 layout"));

    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let ambient_before = norito::to_bytes(&descriptor).expect("encode ambient descriptor");
    let ambient_binding = axt_compute_binding(Buffer::from(canonical))
        .expect("canonical descriptor under alternate ambient flags");
    assert_eq!(
        ambient_binding.to_vec(),
        canonical_binding.to_vec(),
        "canonical binding must be independent of ambient Norito flags"
    );
    assert_eq!(
        norito::to_bytes(&descriptor).expect("encode after canonical binding"),
        ambient_before,
        "canonical decoding must restore the caller's ambient layout"
    );
}

#[test]
fn validation_fee_hash_roles_distinguish_raw_digests_from_iroha_hashes() {
    let hash = Uint8Array::from(vec![0x02; 32]);
    assert_eq!(
        validation_fee_fixed_hash(&hash, "checkpoint")
            .expect("non-zero even-ending raw digest is valid"),
        [0x02; 32]
    );
    assert!(validation_fee_fixed_hash(&Uint8Array::from(vec![0; 32]), "checkpoint").is_err());
    assert!(validation_fee_iroha_hash(&hash, "checkpoint").is_err());
    assert_eq!(
        validation_fee_iroha_hash(&Uint8Array::from(vec![0x03; 32]), "checkpoint")
            .expect("marked Iroha hash"),
        [0x03; 32],
    );
}

fn replication_order_with_timestamps(issued_at: u64, deadline_at: u64) -> ReplicationOrderV1 {
    ReplicationOrderV1 {
        version: 1,
        order_id: [1; 32],
        manifest_cid: vec![1],
        manifest_digest: [1; 32],
        chunking_profile: String::new(),
        target_replicas: 0,
        assignments: Vec::new(),
        issued_at,
        deadline_at,
        sla: sorafs_manifest::capacity::ReplicationOrderSlaV1 {
            ingest_deadline_secs: 0,
            min_availability_percent_milli: 0,
            min_por_success_percent_milli: 0,
        },
        metadata: Vec::new(),
    }
}

fn transaction_builder_for_number_boundary() -> TransactionBuilder {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    TransactionBuilder::new(
        ChainId::from("js-number-boundary"),
        AccountId::new(keypair.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
}

#[test]
fn alias_policy_number_fields_accept_js_max_safe_integer() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");
    let options = JsAliasPolicy {
        positive_ttl_secs: Some(maximum),
        refresh_window_secs: Some(maximum),
        hard_expiry_secs: Some(maximum),
        negative_ttl_secs: Some(maximum),
        revocation_ttl_secs: Some(maximum),
        rotation_max_age_secs: Some(maximum),
        successor_grace_secs: Some(maximum),
        governance_grace_secs: Some(maximum),
    };

    let policy = alias_policy_from_js(Some(&options))
        .expect("policy fields at JavaScript's safe integer limit must be accepted");

    for duration in [
        policy.positive_ttl(),
        policy.refresh_window(),
        policy.hard_expiry(),
        policy.negative_ttl(),
        policy.revocation_ttl(),
        policy.rotation_max_age(),
        policy.successor_grace(),
        policy.governance_grace(),
    ] {
        assert_eq!(duration.as_secs(), JS_MAX_SAFE_INTEGER_U64);
    }
}

#[test]
fn alias_policy_number_fields_above_js_max_safe_integer_return_errors() {
    let over_limit = i64::try_from(JS_MAX_SAFE_INTEGER_U64 + 1)
        .expect("integer immediately above JavaScript's safe limit must fit in i64");
    let cases = [
        (
            "positiveTtlSecs",
            JsAliasPolicy {
                positive_ttl_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "refreshWindowSecs",
            JsAliasPolicy {
                refresh_window_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "hardExpirySecs",
            JsAliasPolicy {
                hard_expiry_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "negativeTtlSecs",
            JsAliasPolicy {
                negative_ttl_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "revocationTtlSecs",
            JsAliasPolicy {
                revocation_ttl_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "rotationMaxAgeSecs",
            JsAliasPolicy {
                rotation_max_age_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "successorGraceSecs",
            JsAliasPolicy {
                successor_grace_secs: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "governanceGraceSecs",
            JsAliasPolicy {
                governance_grace_secs: Some(over_limit),
                ..Default::default()
            },
        ),
    ];

    for (field, options) in cases {
        let error = alias_policy_from_js(Some(&options))
            .expect_err("policy field above JavaScript's safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn sorafs_generated_at_input_enforces_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    assert_eq!(
        parse_sorafs_generated_at_unix(maximum)
            .expect("JavaScript max safe integer must be accepted"),
        JS_MAX_SAFE_INTEGER_U64
    );

    let error = parse_sorafs_generated_at_unix(maximum + 1)
        .expect_err("timestamp above JavaScript's safe integer limit must be rejected");
    assert_eq!(error.status, napi::Status::InvalidArg);
    assert!(error.reason.contains("generated_at_unix"));
    assert!(error.reason.contains("safe integer"));
}

#[test]
fn transaction_timestamp_inputs_enforce_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    let _ = configure_transaction_builder(
        transaction_builder_for_number_boundary(),
        Metadata::default(),
        None,
        Some(maximum),
        Some(maximum),
        None,
    )
    .expect("transaction timestamps at JavaScript's safe integer limit must be accepted");

    for (field, creation_time_ms, ttl_ms) in [
        ("creation_time_ms", Some(maximum + 1), None),
        ("ttl_ms", None, Some(maximum + 1)),
    ] {
        let error = configure_transaction_builder(
            transaction_builder_for_number_boundary(),
            Metadata::default(),
            None,
            creation_time_ms,
            ttl_ms,
            None,
        )
        .expect_err("transaction timestamp above the safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn private_kaigi_timestamp_inputs_enforce_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    assert_eq!(
        normalize_private_kaigi_creation_time_ms(Some(maximum))
            .expect("creation time at JavaScript's safe integer limit must be accepted"),
        JS_MAX_SAFE_INTEGER_U64
    );
    assert_eq!(
        normalize_private_kaigi_ended_at_ms(Some(maximum))
            .expect("end time at JavaScript's safe integer limit must be accepted"),
        Some(JS_MAX_SAFE_INTEGER_U64)
    );

    for (field, error) in [
        (
            "creation_time_ms",
            normalize_private_kaigi_creation_time_ms(Some(maximum + 1))
                .expect_err("creation time above the safe integer limit must be rejected"),
        ),
        (
            "ended_at_ms",
            normalize_private_kaigi_ended_at_ms(Some(maximum + 1))
                .expect_err("end time above the safe integer limit must be rejected"),
        ),
    ] {
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn time_trigger_inputs_enforce_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    let accepted_error = build_time_trigger_action(
        String::new(),
        Vec::new(),
        maximum,
        Some(maximum),
        None,
        None,
    )
    .expect_err("invalid authority must fail after accepting safe timestamp inputs");
    assert!(!accepted_error.reason.contains("safe integer"));

    for (field, start_timestamp_ms, period_ms) in [
        ("start_timestamp_ms", maximum + 1, None),
        ("period_ms", 1, Some(maximum + 1)),
    ] {
        let error = build_time_trigger_action(
            String::new(),
            Vec::new(),
            start_timestamp_ms,
            period_ms,
            None,
            None,
        )
        .expect_err("trigger timestamp above the safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn alias_evaluation_dto_accepts_js_max_safe_integer_fields() {
    let maximum = JS_MAX_SAFE_INTEGER_U64;
    let expected = i64::try_from(maximum).expect("JavaScript safe integer must fit in i64");
    let evaluation = AliasProofEvaluation {
        state: AliasProofState::Fresh,
        rotation_due: false,
        age: std::time::Duration::from_secs(maximum),
        generated_at_unix: maximum,
        expires_at_unix: maximum,
        expires_in: Some(std::time::Duration::from_secs(maximum)),
    };

    let dto = alias_evaluation_to_js(evaluation)
        .expect("JavaScript max safe integer should be representable by the binding");

    assert_eq!(dto.age_seconds, expected);
    assert_eq!(dto.generated_at_unix, expected);
    assert_eq!(dto.expires_at_unix, expected);
    assert_eq!(dto.expires_in_seconds, Some(expected));
}

#[test]
fn alias_evaluation_dto_fields_above_js_max_safe_integer_return_errors() {
    let over_limit = JS_MAX_SAFE_INTEGER_U64 + 1;
    let base = AliasProofEvaluation {
        state: AliasProofState::Fresh,
        rotation_due: false,
        age: std::time::Duration::ZERO,
        generated_at_unix: 1,
        expires_at_unix: 2,
        expires_in: Some(std::time::Duration::from_secs(1)),
    };
    let cases = [
        (
            "age_seconds",
            AliasProofEvaluation {
                age: std::time::Duration::from_secs(over_limit),
                ..base
            },
        ),
        (
            "generated_at_unix",
            AliasProofEvaluation {
                generated_at_unix: over_limit,
                ..base
            },
        ),
        (
            "expires_at_unix",
            AliasProofEvaluation {
                expires_at_unix: over_limit,
                ..base
            },
        ),
        (
            "expires_in_seconds",
            AliasProofEvaluation {
                expires_in: Some(std::time::Duration::from_secs(over_limit)),
                ..base
            },
        ),
    ];

    for (field, evaluation) in cases {
        let error = alias_evaluation_to_js(evaluation)
            .err()
            .expect("out-of-range alias evaluation field must return an error");
        assert_eq!(error.status, napi::Status::GenericFailure);
        assert!(
            error.reason.contains(field),
            "unexpected error for {field}: {error}"
        );
    }
}

#[test]
fn alias_evaluation_now_secs_enforces_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    let accepted_error = sorafs_evaluate_alias_proof(String::new(), None, Some(maximum))
        .err()
        .expect("empty proof must be rejected after accepting the timestamp");
    assert!(accepted_error.reason.contains("proof must not be empty"));

    let rejected_error = sorafs_evaluate_alias_proof(String::new(), None, Some(maximum + 1))
        .err()
        .expect("timestamp above JavaScript's safe integer limit must be rejected");
    assert_eq!(rejected_error.status, napi::Status::InvalidArg);
    assert!(rejected_error.reason.contains("now_secs"));
    assert!(rejected_error.reason.contains("safe integer"));
}

#[test]
fn alias_fixture_explicit_timestamps_enforce_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");
    let over_limit = maximum + 1;
    let accepted = resolve_fixture_timestamps(
        &JsAliasProofFixtureOptions {
            generated_at_unix: Some(maximum - 1),
            expires_at_unix: Some(maximum),
            ..Default::default()
        },
        0,
    )
    .expect("timestamps through JavaScript's safe integer limit must be accepted");
    assert_eq!(
        accepted,
        (JS_MAX_SAFE_INTEGER_U64 - 1, JS_MAX_SAFE_INTEGER_U64)
    );

    for (field, options) in [
        (
            "generatedAtUnix",
            JsAliasProofFixtureOptions {
                generated_at_unix: Some(over_limit),
                expires_at_unix: Some(over_limit + 1),
                ..Default::default()
            },
        ),
        (
            "expiresAtUnix",
            JsAliasProofFixtureOptions {
                generated_at_unix: Some(1),
                expires_at_unix: Some(over_limit),
                ..Default::default()
            },
        ),
    ] {
        let error = resolve_fixture_timestamps(&options, 0)
            .expect_err("timestamp above JavaScript's safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn alias_fixture_default_manifest_cid_is_canonical() {
    let cid = resolve_manifest_cid(&JsAliasProofFixtureOptions::default())
        .expect("default manifest CID should resolve");

    assert_eq!(
        cid,
        sorafs_manifest::canonical_manifest_root_cid([0xAA; 32])
    );
}

#[test]
fn alias_fixture_epoch_overrides_enforce_js_safe_integer_range() {
    let maximum =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");
    let over_limit = maximum + 1;
    let accepted = resolve_fixture_epochs(&JsAliasProofFixtureOptions {
        bound_at_epoch: Some(maximum),
        expiry_epoch: Some(maximum),
        ..Default::default()
    })
    .expect("epoch overrides through JavaScript's safe integer limit must be accepted");
    assert_eq!(accepted, (JS_MAX_SAFE_INTEGER_U64, JS_MAX_SAFE_INTEGER_U64));

    for (field, options) in [
        (
            "boundAtEpoch",
            JsAliasProofFixtureOptions {
                bound_at_epoch: Some(over_limit),
                ..Default::default()
            },
        ),
        (
            "expiryEpoch",
            JsAliasProofFixtureOptions {
                expiry_epoch: Some(over_limit),
                ..Default::default()
            },
        ),
    ] {
        let error = resolve_fixture_epochs(&options)
            .expect_err("epoch above JavaScript's safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn alias_fixture_default_expiry_accepts_js_max_safe_integer() {
    let generated_at_unix = i64::try_from(JS_MAX_SAFE_INTEGER_U64 - SORAFS_ALIAS_POSITIVE_TTL_SECS)
        .expect("JavaScript safe integer must fit in i64");
    let expected_expiry =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    let fixture = sorafs_alias_proof_fixture(Some(JsAliasProofFixtureOptions {
        generated_at_unix: Some(generated_at_unix),
        ..Default::default()
    }))
    .expect("default expiry at the JavaScript safe integer limit should be representable");

    assert_eq!(fixture.generated_at_unix, generated_at_unix);
    assert_eq!(fixture.expires_at_unix, expected_expiry);
}

#[test]
fn alias_fixture_default_expiry_above_js_max_safe_integer_returns_error() {
    let generated_at_unix =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64 - SORAFS_ALIAS_POSITIVE_TTL_SECS + 1)
            .expect("JavaScript safe integer must fit in i64");

    let error = sorafs_alias_proof_fixture(Some(JsAliasProofFixtureOptions {
        generated_at_unix: Some(generated_at_unix),
        ..Default::default()
    }))
    .err()
    .expect("out-of-range default expiry must return an error");

    assert_eq!(error.status, napi::Status::InvalidArg);
    assert!(error.reason.contains("default expiresAtUnix"));
}

#[test]
fn replication_assignment_slice_gib_accepts_js_max_safe_integer() {
    let assignments =
        to_js_replication_assignments(vec![sorafs_manifest::capacity::ReplicationAssignmentV1 {
            provider_id: [1; 32],
            slice_gib: JS_MAX_SAFE_INTEGER_U64,
            lane: None,
        }])
        .expect("JavaScript max safe integer should be representable by the binding");

    assert_eq!(assignments.len(), 1);
    assert_eq!(
        assignments[0].slice_gib,
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64")
    );
}

#[test]
fn replication_assignment_slice_gib_above_js_max_safe_integer_returns_error() {
    let error =
        to_js_replication_assignments(vec![sorafs_manifest::capacity::ReplicationAssignmentV1 {
            provider_id: [1; 32],
            slice_gib: JS_MAX_SAFE_INTEGER_U64 + 1,
            lane: None,
        }])
        .err()
        .expect("slice_gib above JavaScript's safe integer limit must return an error");

    assert_eq!(error.status, napi::Status::GenericFailure);
    assert!(error.reason.contains("slice_gib"));
}

#[test]
fn replication_order_timestamps_accept_js_max_safe_integer() {
    let order = to_js_replication_order(replication_order_with_timestamps(
        JS_MAX_SAFE_INTEGER_U64,
        JS_MAX_SAFE_INTEGER_U64,
    ))
    .expect("JavaScript max safe integer should be representable by the binding");
    let expected =
        i64::try_from(JS_MAX_SAFE_INTEGER_U64).expect("JavaScript safe integer must fit in i64");

    assert_eq!(order.issued_at_unix, expected);
    assert_eq!(order.deadline_at_unix, expected);
}

#[test]
fn replication_order_timestamps_above_js_max_safe_integer_return_errors() {
    let over_limit = JS_MAX_SAFE_INTEGER_U64 + 1;
    for (field, order) in [
        (
            "issued_at",
            replication_order_with_timestamps(over_limit, 1),
        ),
        (
            "deadline_at",
            replication_order_with_timestamps(1, over_limit),
        ),
    ] {
        let error = to_js_replication_order(order)
            .err()
            .expect("timestamp above JavaScript's safe integer limit must be rejected");
        assert_eq!(error.status, napi::Status::GenericFailure);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("safe integer"));
    }
}

#[test]
fn confidential_chain_ids_reject_aliasing_whitespace() {
    assert_eq!(
        strict_confidential_chain_id("00000000-0000-0000-0000-000000000001"),
        Ok("00000000-0000-0000-0000-000000000001")
    );
    for invalid in ["", " ", " chain", "chain ", "\tchain", "chain\n"] {
        assert!(strict_confidential_chain_id(invalid).is_err());
    }
}

use std::{fs, io::Cursor, path::PathBuf, str::FromStr, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    HasMetadata,
    account::AccountId,
    asset::id::{AssetDefinitionId, AssetId},
    da::{
        manifest::{ChunkCommitment, ChunkRole, DaManifestV1},
        types::{
            BlobClass, BlobCodec, BlobDigest, ErasureProfile, ExtraMetadata, MetadataEntry,
            MetadataVisibility, RetentionPolicy, StorageTicketId,
        },
    },
    domain::DomainId,
    events::EventFilterBox,
    isi::{
        Burn, BurnBox, CreateKaigi, CustomInstruction, InstructionBox, JoinKaigi, LeaveKaigi, Mint,
        MintBox, RecordKaigiUsage, RegisterBox, RegisterKaigiRelay, RegisterPeerWithPop,
        SetKaigiRelayManifest, Transfer, TransferBox, Unregister, UnregisterBox,
        governance::{
            AtWindow, CastPlainBallot, CastZkBallot, EnactReferendum, FinalizeReferendum,
            PersistCouncilForEpoch, ProposeDeployContract, ProposeValidationFeePolicy,
            RegisterCitizen, VotingMode,
        },
        smart_contract_code::{
            ActivateContractInstance, RegisterSmartContractBytes, RegisterSmartContractCode,
        },
    },
    kaigi::{
        KaigiId, KaigiParticipantCommitment, KaigiParticipantNullifier, KaigiPrivacyMode,
        KaigiRelayHop, KaigiRelayManifest, KaigiRelayRegistration, KaigiRoomPolicy, NewKaigi,
    },
    metadata::Metadata,
    ministry::{
        AgendaEvidenceAttachment, AgendaEvidenceKind, AgendaProposalAction,
        AgendaProposalSubmitter, AgendaProposalSummary, AgendaProposalTarget, AgendaProposalV1,
    },
    name::Name,
    nexus::LaneId,
    nft::NftId,
    peer::{Peer, PeerId},
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    rwa::{NewRwa, RwaControlPolicy, RwaId, RwaParentRef},
    smart_contract::manifest::{
        AccessSetHints, ContractManifest, EntryPointKind, EntrypointDescriptor,
        EntrypointParamDescriptor, KotobaTranslation, KotobaTranslationEntry,
    },
    transaction::{
        Executable, IvmBytecode, IvmProved, TransactionSubmissionReceipt,
        TransactionSubmissionReceiptPayload,
    },
    trigger::TriggerId,
    validation_fee::{
        VALIDATION_FEE_DS_SCALE, VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS, ValidationFeeChargingMode,
        ValidationFeePlainElectorateEligibilityRuleV1, ValidationFeePlainElectorateRulesV1,
        ValidationFeeTreasuryPayoutBindingV1, ValidationFeeTreasuryPayoutRecipientV1,
        initial_validation_fee_amount, validation_fee_payout_batch_sbd,
        validation_fee_payout_max_xor, validation_fee_payout_min_xor,
        validation_fee_payout_recipient_share,
    },
};
use norito::{
    NoritoDeserialize,
    codec::{Decode as NoritoDecode, Encode as NoritoEncode},
    from_bytes,
    json::{self, Value},
    to_bytes,
};
use sorafs_car::{
    CarBuildPlan, CarWriter, chunker_registry, fetch_plan::chunk_fetch_plan_to_string,
};
use sorafs_chunker::ChunkProfile;
use sorafs_manifest::{
    ChunkingProfileV1, CouncilSignature, GovernanceProofs, ManifestBuilder, PinPolicy,
    StorageClass, StreamTokenBodyV1, StreamTokenV1,
};
use sorafs_orchestrator::{
    AnonymityPolicy, GatewayCarVerification, OrchestratorConfig, PolicyOverride, PolicyReport,
    PolicyStatus, RolloutPhase, TransportPolicy, prelude::BrowserExtensionManifest,
    proxy::ProxyMode, taikai_cache::PromotionStats,
};
use tempfile::tempdir;

use super::*;

#[test]
fn subscription_draft_instruction_json_roundtrips() {
    let authority = AccountId::new(
        KeyPair::random_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let trigger_id: TriggerId = "sub_bill_demo".parse().expect("trigger id");
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            Executable::from(Vec::<InstructionBox>::new()),
            Repeats::Indefinitely,
            authority,
            TimeEventFilter::new(ExecutionTime::PreCommit),
        ),
    );
    let register =
        InstructionBox::from(RegisterBox::Trigger(Register::<Trigger>::trigger(trigger)));
    let register_json =
        instruction_to_json_value(&register).expect("register trigger instruction JSON");
    let register_fields = register_json
        .get("Register")
        .and_then(json::Value::as_object)
        .and_then(|value| value.get("Trigger"))
        .and_then(json::Value::as_object)
        .expect("register trigger fields");
    let trigger_id_literal = trigger_id.to_string();
    assert_eq!(
        register_fields.get("id").and_then(json::Value::as_str),
        Some(trigger_id_literal.as_str()),
    );
    let reparsed_register =
        value_to_instruction(register_json).expect("parse register trigger instruction JSON");
    assert_eq!(
        InstructionTrait::dyn_encode(&*register),
        InstructionTrait::dyn_encode(&*reparsed_register),
    );

    let nft_id: NftId = "sub_demo$subscriptions.universal"
        .parse()
        .expect("subscription NFT id");
    let set = InstructionBox::from(SetKeyValue::nft(
        nft_id.clone(),
        "subscription".parse().expect("subscription metadata key"),
        Json::new("active"),
    ));
    let set_json = instruction_to_json_value(&set).expect("set NFT value instruction JSON");
    let set_fields = set_json
        .get("SetKeyValue")
        .and_then(json::Value::as_object)
        .and_then(|value| value.get("Nft"))
        .and_then(json::Value::as_object)
        .expect("set NFT value fields");
    let nft_id_literal = nft_id.to_string();
    assert_eq!(
        set_fields.get("object").and_then(json::Value::as_str),
        Some(nft_id_literal.as_str()),
    );
    let reparsed_set =
        value_to_instruction(set_json).expect("parse set NFT value instruction JSON");
    assert_eq!(
        InstructionTrait::dyn_encode(&*set),
        InstructionTrait::dyn_encode(&*reparsed_set),
    );
}

#[test]
fn subscription_trigger_action_inspection_binds_first_release_semantics() {
    use iroha_data_model::{
        events::execute_trigger::ExecuteTriggerEventFilter,
        subscription::{SUBSCRIPTION_TRIGGER_REF_METADATA_KEY, SubscriptionTriggerRef},
    };

    let authority = AccountId::new(
        KeyPair::random_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let subscription_id: NftId = "sub_demo$subscriptions.universal"
        .parse()
        .expect("subscription NFT id");
    let max_cycles = NonZeroU64::new(17).expect("positive cycle limit");
    let mut metadata = Metadata::default();
    metadata.insert(
        SUBSCRIPTION_TRIGGER_REF_METADATA_KEY
            .parse()
            .expect("subscription reference key"),
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: subscription_id.clone(),
        }),
    );
    let billing_action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(
            subscription_syscall_program_bytes(
                kotodama_lang::syscalls::SYSCALL_SUBSCRIPTION_BILL,
                max_cycles,
            ),
        )),
        Repeats::Exactly(1),
        authority.clone(),
        TimeEventFilter(ExecutionTime::Schedule(TimeSchedule {
            start_ms: 42_000,
            period_ms: None,
        })),
    )
    .with_metadata(metadata);
    let encoded_billing = json::to_value(&billing_action)
        .expect("billing action JSON")
        .as_str()
        .expect("encoded billing action")
        .to_owned();
    let billing_summary: json::Value = json::from_json(
        &inspect_subscription_trigger_action(encoded_billing)
            .expect("inspect billing subscription trigger"),
    )
    .expect("billing summary JSON");
    assert_eq!(
        billing_summary["kind"],
        json::Value::String("billing".to_owned())
    );
    assert_eq!(billing_summary["charge_at_ms"].as_u64(), Some(42_000));
    let subscription_id_literal = subscription_id.to_string();
    assert_eq!(
        billing_summary["subscription_id"].as_str(),
        Some(subscription_id_literal.as_str())
    );

    let usage_trigger_id: TriggerId = "sub_usage_demo".parse().expect("usage trigger id");
    let usage_action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(
            subscription_syscall_program_bytes(
                kotodama_lang::syscalls::SYSCALL_SUBSCRIPTION_RECORD_USAGE,
                max_cycles,
            ),
        )),
        Repeats::Indefinitely,
        authority.clone(),
        ExecuteTriggerEventFilter::new()
            .for_trigger(usage_trigger_id.clone())
            .under_authority(authority),
    );
    let encoded_usage = json::to_value(&usage_action)
        .expect("usage action JSON")
        .as_str()
        .expect("encoded usage action")
        .to_owned();
    let usage_summary: json::Value = json::from_json(
        &inspect_subscription_trigger_action(encoded_usage)
            .expect("inspect usage subscription trigger"),
    )
    .expect("usage summary JSON");
    assert_eq!(
        usage_summary["kind"],
        json::Value::String("usage".to_owned())
    );
    let usage_trigger_id_literal = usage_trigger_id.to_string();
    assert_eq!(
        usage_summary["trigger_id"].as_str(),
        Some(usage_trigger_id_literal.as_str())
    );
}

#[test]
fn soracloud_hf_deploy_request_uses_current_quantity_contract() {
    let request_json = soracloud_build_hf_deploy_request_json(
        "openai/demo-model".to_owned(),
        Some("main".to_owned()),
        "demo-model".to_owned(),
        "demo_model_service".to_owned(),
        Some("demo_agent".to_owned()),
        "warm".to_owned(),
        "86400000".to_owned(),
        "4cuvDVPuLBKJyN6dPbRQhmLh68sU".to_owned(),
        "10000".to_owned(),
        "12".repeat(32),
    )
    .expect("build signed HF request");
    let request: json::Value = json::from_json(&request_json).expect("parse signed HF request");
    let payload = request
        .get("payload")
        .and_then(json::Value::as_object)
        .expect("HF request payload");
    assert_eq!(
        payload.get("base_fee").and_then(json::Value::as_str),
        Some("0.00001"),
    );
    assert!(!payload.contains_key("base_fee_nanos"));
}

#[test]
fn soracloud_hf_draft_instruction_json_roundtrips() {
    let request_json = soracloud_build_hf_deploy_request_json(
        "openai/demo-model".to_owned(),
        Some("main".to_owned()),
        "demo-model".to_owned(),
        "demo_model_service".to_owned(),
        None,
        "warm".to_owned(),
        "86400000".to_owned(),
        "4cuvDVPuLBKJyN6dPbRQhmLh68sU".to_owned(),
        "10000".to_owned(),
        "12".repeat(32),
    )
    .expect("build signed HF request");
    let request: json::Value = json::from_json(&request_json).expect("parse signed HF request");
    let provenance: ManifestProvenance = json::from_value(
        request
            .get("provenance")
            .cloned()
            .expect("deploy provenance"),
    )
    .expect("decode deploy provenance");
    let instruction = iroha_data_model::isi::soracloud::JoinSoracloudHfSharedLease {
        repo_id: "openai/demo-model".to_owned(),
        resolved_revision: "main".to_owned(),
        model_name: "demo-model".to_owned(),
        service_name: "demo_model_service".parse().expect("service name"),
        apartment_name: None,
        storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
        lease_term_ms: 86_400_000,
        lease_asset_definition_id: "4cuvDVPuLBKJyN6dPbRQhmLh68sU"
            .parse()
            .expect("asset definition"),
        base_fee: "0.00001".parse().expect("base fee"),
        resource_profile: None,
        max_compute_reservation_fee: "0.000008".parse().expect("max compute reservation fee"),
        provenance,
    };
    let boxed = InstructionBox::from(instruction);
    let json_value = instruction_to_json_value(&boxed).expect("instruction JSON");
    let reparsed = value_to_instruction(json_value).expect("parse instruction JSON");
    assert_eq!(
        InstructionTrait::id(&*boxed),
        InstructionTrait::id(&*reparsed),
    );
    assert_eq!(
        InstructionTrait::dyn_encode(&*boxed),
        InstructionTrait::dyn_encode(&*reparsed),
    );
}

fn canonical_kotodama_request(source: &str) -> JsKotodamaCompileRequest {
    JsKotodamaCompileRequest {
        source: source.to_owned(),
        source_name: None,
        zk: false,
    }
}

#[test]
fn multi_source_invalid_plan_is_a_structured_non_retryable_error() {
    let error = multi_source_js_error(MultiSourceError::InvalidPlan(
        sorafs_car::CarPlanError::EmptyInput,
    ));
    assert_eq!(error.status, napi::Status::GenericFailure);
    let payload: Value = json::from_str(&error.reason).expect("structured error JSON");
    assert_eq!(payload["kind"], Value::String("multi_source".to_owned()));
    assert_eq!(payload["code"], Value::String("invalid_plan".to_owned()));
    assert_eq!(payload["retryable"], Value::Bool(false));
    assert_eq!(
        payload["details"],
        Value::String("input payload is empty".to_owned())
    );
}

#[test]
fn canonical_kotodama_binding_returns_full_artifact_manifest() {
    let request = canonical_kotodama_request(
        r#"seiyaku Demo {
            hajimari() {}
            kaizen() {}
            kotoage fn run() authorize("RunDemo") {}
            view fn ping() -> int { return 1; }
        }"#,
    );
    let result = compile_kotodama_request(&request).expect("compile canonical Kotodama source");
    assert!(result.ok);
    assert!(result.diagnostics_json.is_none());
    let output = result.output.expect("successful compiler output");
    assert!(!output.artifact_bytes.is_empty());
    assert!(output.manifest_json.contains("compiler_fingerprint"));
    for branded in ["Kotoage", "View", "Hajimari", "Kaizen"] {
        assert!(
            output.manifest_json.contains(branded),
            "manifest omitted branded entrypoint kind {branded}: {}",
            output.manifest_json
        );
    }
    for retired in ["Public", "Init", "Upgrade"] {
        assert!(
            !output
                .manifest_json
                .contains(&format!(r#""kind":"{retired}""#)),
            "manifest exposed retired English entrypoint kind {retired}: {}",
            output.manifest_json
        );
    }
    assert_eq!(output.code_hash.len(), 64);
    assert_eq!(output.abi_hash.len(), 64);
    assert!(output.source_map_json.contains("\"kind\": \"source-map\""));
    assert!(output.source_map_json.contains(&output.code_hash));
    assert!(output.budget_report_json.contains("\"kind\": \"budget\""));
    assert!(output.budget_report_json.contains(&output.code_hash));
}

#[test]
fn canonical_kotodama_binding_preserves_structured_unicode_diagnostics() {
    let source = "seiyaku Demo {\n🙂\n🙂\n}";
    let request = kotodama_lang::session::CompileRequest {
        source,
        source_name: None,
    };
    let expected = kotodama_lang::session::CompilerSession::default()
        .build(request)
        .expect_err("invalid Unicode tokens must fail compilation");
    assert!(
        expected.diagnostics.len() >= 2,
        "independent invalid tokens must produce multiple diagnostics"
    );
    let spans = expected
        .diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.primary_span.as_ref())
        .map(|span| (span.start.line, span.start.column, span.end.column))
        .collect::<Vec<_>>();
    assert!(spans.contains(&(2, 1, 2)));
    assert!(spans.contains(&(3, 1, 2)));

    let result = compile_kotodama_request(&canonical_kotodama_request(source))
        .expect("render compiler diagnostics");
    assert!(!result.ok);
    assert!(result.output.is_none());
    let expected_json = expected.render_json().expect("render expected diagnostics");
    assert_eq!(
        result.diagnostics_json.as_deref(),
        Some(expected_json.as_str()),
        "the binding must expose the canonical Norito JSON without reformatting fields"
    );
}

#[test]
fn canonical_kotodama_request_preserves_source_name_and_selects_zk_policy() {
    let source = r#"
seiyaku Privacy {
  kotoage fn commit() authorize("CanCommitPrivateInput") {
let Secret<int> value = crypto::private_input(0);
let Secret<int> blinding = crypto::private_input(1);
let commitment = crypto::valcom(left: value, right: blinding);
crypto::commit_output();
  }
}
"#;
    let request = JsKotodamaCompileRequest {
        source: source.to_owned(),
        source_name: Some("contracts/privacy.ko".to_owned()),
        zk: true,
    };
    let result = compile_kotodama_request(&request).expect("compile canonical ZK request");
    assert!(result.ok);
    let output = result.output.expect("successful ZK compiler output");
    assert!(output.source_map_json.contains("contracts/privacy.ko"));
    assert!(output.budget_report_json.contains("contracts/privacy.ko"));

    let non_zk = JsKotodamaCompileRequest {
        zk: false,
        ..request
    };
    let result = compile_kotodama_request(&non_zk).expect("render non-ZK diagnostics");
    assert!(!result.ok);
    assert!(
        result
            .diagnostics_json
            .as_deref()
            .is_some_and(|diagnostics| diagnostics.contains("E_SECRET_REQUIRES_ZK"))
    );
}

#[test]
fn canonical_kotodama_request_rejects_unbounded_or_control_source_names() {
    for source_name in [
        String::new(),
        "contracts/private\nleak.ko".to_owned(),
        "x".repeat(MAX_KOTODAMA_SOURCE_NAME_BYTES + 1),
    ] {
        let request = JsKotodamaCompileRequest {
            source: "seiyaku Demo { view fn ping() -> int { return 1; } }".to_owned(),
            source_name: Some(source_name),
            zk: false,
        };
        assert!(compile_kotodama_request(&request).is_err());
    }
}

#[test]
fn disabled_local_fetch_integrity_checks_are_invalid_arguments() {
    for field in ["verify_digests", "verify_lengths"] {
        let error = map_local_fetch_error(LocalFetchError::IntegrityVerificationDisabled(field));
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(error.reason.contains(field));
        assert!(error.reason.contains("must remain enabled"));
    }
}

#[test]
fn privacy_compiled_profile_catalog_is_the_exact_closed_local_registry() {
    let catalog = privacy_compiled_profile_catalog().expect("compiled-profile catalog");
    catalog
        .validate()
        .expect("canonical compiled-profile catalog");
    assert_eq!(catalog.protocols.len(), PrivacyProtocolIdV1::COUNT);
    assert!(
        catalog
            .protocols
            .iter()
            .map(|row| row.protocol_id)
            .eq(PrivacyProtocolIdV1::ALL)
    );
}

#[test]
fn privacy_compiled_profile_catalog_napi_archive_round_trips_and_rejects_substitution() {
    let bytes = privacy_compiled_profile_catalog_v1()
        .expect("encode N-API compiled-profile catalog")
        .to_vec();
    assert_eq!(
        privacy_validate_compiled_profile_catalog_v1(Uint8Array::from(bytes.clone())),
        iroha_data_model::privacy::PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid
            .code()
    );
    let catalog: PrivacyCompiledProfileCatalogV1 =
        norito::decode_from_bytes(&bytes).expect("decode N-API compiled-profile catalog");
    catalog.validate().expect("N-API compiled-profile catalog");
    assert_eq!(catalog.protocols.len(), PrivacyProtocolIdV1::COUNT);
    assert!(
        norito::decode_from_bytes::<iroha_data_model::privacy::PrivacyCapabilitySnapshotV1>(&bytes)
            .is_err(),
        "a local compiled-profile catalog must not decode as network readiness"
    );
    assert!(
        !iroha_data_model::privacy::validate_privacy_capability_archive_v1(&bytes).is_valid(),
        "a local compiled-profile catalog must not pass snapshot admission"
    );

    let mut one_byte_fake = norito::encode_canonical(&0_u8).expect("encode one-byte fake");
    one_byte_fake[6..22].copy_from_slice(&bytes[6..22]);
    assert_ne!(
        privacy_validate_compiled_profile_catalog_v1(Uint8Array::from(one_byte_fake)),
        iroha_data_model::privacy::PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid
            .code()
    );

    let mut substituted = catalog;
    let profile = substituted
        .protocols
        .iter_mut()
        .find_map(|row| match &mut row.compiled_profile {
            iroha_data_model::privacy::PrivacyCompiledProfileResultV1::Available(profile) => {
                Some(profile)
            }
            iroha_data_model::privacy::PrivacyCompiledProfileResultV1::Unavailable(_) => None,
        })
        .expect("at least one compiled profile");
    let mut digest = *profile.parameter_digest.as_bytes();
    digest[0] ^= 0x80;
    profile.parameter_digest = iroha_data_model::privacy::PrivacyParameterDigestV1::new(digest);
    profile
        .validate()
        .expect("substituted profile remains structurally valid");
    let substituted = norito::encode_canonical(&substituted).expect("encode substitution");
    assert_eq!(
        iroha_data_model::privacy::validate_privacy_compiled_profile_catalog_archive_v1(
            &substituted,
        ),
        iroha_data_model::privacy::PrivacyCompiledProfileCatalogArchiveValidationStatusV1::Valid,
        "the generic validator must accept the structurally valid substitution",
    );
    assert_eq!(
        privacy_validate_compiled_profile_catalog_v1(Uint8Array::from(substituted)),
        iroha_data_model::privacy::PrivacyCompiledProfileCatalogArchiveValidationStatusV1::InvalidCatalog
            .code()
    );
}

fn disable_packed_struct_once() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(ensure_packed_struct_disabled);
}

fn hash_literal(byte: u8) -> String {
    let mut buf = [byte; Hash::LENGTH];
    buf[buf.len() - 1] |= 1;
    let hash = Hash::prehashed(buf);
    match json::to_value(&hash).expect("hash json value") {
        Value::String(s) => s,
        other => panic!("expected hash literal string, got {other:?}"),
    }
}

#[test]
fn build_kaigi_roster_join_proof_emits_envelope() {
    let proof = build_kaigi_roster_join_proof_bytes(&[0x42; 32], &empty_roster_root_hash())
        .expect("build proof");

    assert_eq!(proof.commitment.len(), Hash::LENGTH);
    assert_eq!(proof.nullifier.len(), Hash::LENGTH);
    assert_eq!(proof.roster_root.len(), Hash::LENGTH);
    assert!(!proof.proof.is_empty());

    let envelope: iroha_data_model::zk::OpenVerifyEnvelope =
        norito::decode_from_bytes(proof.proof.as_ref()).expect("decode envelope");
    assert_eq!(envelope.circuit_id, KAIGI_ROSTER_BACKEND);
    assert_eq!(envelope.public_inputs, KAIGI_ROSTER_PUBLIC_INPUTS_DESC);
}

#[test]
fn lane_relay_envelope_sample_uses_checked_validator_generation() {
    let sample =
        lane_relay_envelope_sample().expect("checked validator generation for relay sample");

    assert!(!sample.valid.is_empty());
    assert!(!sample.tampered.is_empty());
}

#[test]
fn crypto_keypair_exports_checked_public_key_payload() {
    let seed = vec![0xA5; 32];
    let expected =
        KeyPair::try_from_seed(seed.clone(), Algorithm::Ed25519).expect("checked seed keypair");
    let (_, expected_public_key) = expected
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");

    let keypair = crypto_keypair(Some("ed25519".to_owned()), Some(Uint8Array::from(seed)))
        .expect("derive keypair");

    assert_eq!(keypair.algorithm, Algorithm::Ed25519.as_static_str());
    assert_eq!(keypair.public_key.as_ref(), expected_public_key);
}

#[test]
fn ed25519_keypair_derives_checked_public_key_payload() {
    let seed = vec![0x5C; 32];
    let expected =
        KeyPair::try_from_seed(seed.clone(), Algorithm::Ed25519).expect("checked seed keypair");
    let (_, expected_public_key) = expected
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");

    let keypair = ed25519_keypair(Some(Uint8Array::from(seed))).expect("derive keypair");

    assert_eq!(keypair.algorithm, Algorithm::Ed25519.as_static_str());
    assert_eq!(keypair.public_key.as_ref(), expected_public_key);
}

#[test]
fn keypair_bindings_reject_non_cryptographic_seed_lengths() {
    let short = Uint8Array::from(b"human password".to_vec());
    let err = ed25519_keypair(Some(short))
        .err()
        .expect("short Ed25519 seed must fail");
    assert!(err.reason.contains("exactly 32 bytes"));

    let short = Uint8Array::from(b"human password".to_vec());
    let err = crypto_keypair(Some("secp256k1".to_owned()), Some(short))
        .err()
        .expect("short generic seed must fail");
    assert!(err.reason.contains("exactly 32 bytes"));
}

#[test]
fn crypto_keypair_random_path_uses_checked_generation() {
    let keypair = crypto_keypair(Some("ed25519".to_owned()), None)
        .expect("checked random keypair generation");

    assert_eq!(keypair.algorithm, Algorithm::Ed25519.as_static_str());
    assert_eq!(keypair.public_key.len(), 32);
}

#[test]
fn crypto_public_key_from_private_exports_checked_payload() {
    let mut private_key_bytes = [0u8; 32];
    private_key_bytes[31] = 1;
    let private_key =
        PrivateKey::from_bytes(Algorithm::Secp256k1, &private_key_bytes).expect("private key");
    let public_key = PublicKey::from(private_key);
    let (_, expected_public_key) = public_key
        .try_to_bytes()
        .expect("checked public-key payload");

    let public_key = crypto_public_key_from_private(
        "secp256k1".to_owned(),
        Uint8Array::from(private_key_bytes.to_vec()),
    )
    .expect("derive public key");

    assert_eq!(public_key.as_ref(), expected_public_key);
}

#[test]
fn crypto_sign_exports_verifiable_signature() {
    let seed = vec![0x33; 32];
    let message = b"js-host-crypto-sign";
    let keypair =
        KeyPair::try_from_seed(seed.clone(), Algorithm::Ed25519).expect("checked seed keypair");
    let (_, public_key) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");

    let signature = crypto_sign(
        "ed25519".to_owned(),
        Uint8Array::from(seed),
        Uint8Array::from(message.to_vec()),
    )
    .expect("crypto sign");

    let verified = crypto_verify(
        "ed25519".to_owned(),
        Uint8Array::from(public_key.to_vec()),
        Uint8Array::from(message.to_vec()),
        Uint8Array::from(signature.as_ref().to_vec()),
    )
    .expect("crypto verify");
    assert!(verified);
}

#[test]
fn crypto_verify_rejects_all_zero_signature_material() {
    let seed = vec![0x33; 32];
    let message = b"js-host-crypto-sign";
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("checked seed keypair");
    let (_, public_key) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");
    let signature = vec![0_u8; 64];

    let verified = crypto_verify(
        "ed25519".to_owned(),
        Uint8Array::from(public_key.to_vec()),
        Uint8Array::from(message.to_vec()),
        Uint8Array::from(signature),
    )
    .expect("crypto verify");

    assert!(!verified);
}

#[test]
fn crypto_verify_rejects_malformed_ed25519_signature_r() {
    const SMALL_ORDER_R: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_R: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];

    let seed = vec![0x33; 32];
    let message = b"js-host-crypto-sign";
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("checked seed keypair");
    let (_, public_key) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");
    let valid_signature = Signature::try_new(keypair.private_key(), message)
        .expect("checked Ed25519 JS host fixture signature");

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_R),
        ("noncanonical", NONCANONICAL_R),
    ] {
        let mut signature = valid_signature.payload().to_vec();
        signature[..replacement_r.len()].copy_from_slice(&replacement_r);
        let verified = crypto_verify(
            "ed25519".to_owned(),
            Uint8Array::from(public_key.to_vec()),
            Uint8Array::from(message.to_vec()),
            Uint8Array::from(signature),
        )
        .expect("crypto verify should return false for malformed material");

        assert!(!verified, "{label} Ed25519 signature R must not verify");
    }
}

#[test]
fn crypto_verify_rejects_malformed_mldsa_signature_lengths() {
    let seed = vec![0x44; 32];
    let message = b"js-host-crypto-mldsa-sign";
    let keypair = KeyPair::try_from_seed(seed, Algorithm::MlDsa).expect("checked ML-DSA keypair");
    let (_, public_key) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked ML-DSA public-key payload");
    let (_alg, private_key) = keypair.private_key().to_bytes();
    let public_key = public_key.to_vec();
    let signature = crypto_sign(
        "mldsa".to_owned(),
        Uint8Array::from(private_key),
        Uint8Array::from(message.to_vec()),
    )
    .expect("crypto sign");
    assert!(
        crypto_verify(
            "mldsa".to_owned(),
            Uint8Array::from(public_key.clone()),
            Uint8Array::from(message.to_vec()),
            Uint8Array::from(signature.as_ref().to_vec()),
        )
        .expect("crypto verify"),
        "valid ML-DSA signature must verify"
    );
    let mut short = signature.as_ref().to_vec();
    short.pop();
    let mut overlong = signature.as_ref().to_vec();
    overlong.push(0x42);

    for (label, malformed) in [
        ("short", short),
        ("overlong", overlong),
        ("all-zero", vec![0_u8; signature.as_ref().len()]),
    ] {
        let verified = crypto_verify(
            "mldsa".to_owned(),
            Uint8Array::from(public_key.clone()),
            Uint8Array::from(message.to_vec()),
            Uint8Array::from(malformed),
        )
        .expect("crypto verify should return false for malformed material");

        assert!(!verified, "{label} ML-DSA signature must not verify");
    }
}

#[test]
fn crypto_verify_rejects_malformed_ed25519_public_key_material() {
    const SMALL_ORDER_PUBLIC_KEY: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_PUBLIC_KEY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];

    let seed = vec![0x33; 32];
    let message = b"js-host-crypto-public-key-admission";
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("checked seed keypair");
    let signature = Signature::try_new(keypair.private_key(), message)
        .expect("checked Ed25519 JS host fixture signature");

    for (label, public_key, expected) in [
        ("all-zero", [0_u8; 32], "all zero"),
        ("small-order", SMALL_ORDER_PUBLIC_KEY, "small-order"),
        ("noncanonical", NONCANONICAL_PUBLIC_KEY, "canonical"),
    ] {
        let err = crypto_verify(
            "ed25519".to_owned(),
            Uint8Array::from(public_key.to_vec()),
            Uint8Array::from(message.to_vec()),
            Uint8Array::from(signature.payload().to_vec()),
        )
        .expect_err("malformed Ed25519 public key must fail admission");
        let message = err.to_string();

        assert!(
            message.contains(expected),
            "{label} public key produced unexpected error: {message}"
        );
    }
}

#[test]
fn crypto_public_key_multihash_rejects_malformed_ed25519_public_key_material() {
    const SMALL_ORDER_PUBLIC_KEY: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_PUBLIC_KEY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];

    for (label, public_key, expected) in [
        ("all-zero", [0_u8; 32], "all zero"),
        ("small-order", SMALL_ORDER_PUBLIC_KEY, "small-order"),
        ("noncanonical", NONCANONICAL_PUBLIC_KEY, "canonical"),
    ] {
        let err = crypto_public_key_multihash(
            "ed25519".to_owned(),
            Uint8Array::from(public_key.to_vec()),
        )
        .expect_err("malformed Ed25519 public key must fail multihash admission");
        let message = err.to_string();

        assert!(
            message.contains(expected),
            "{label} public key produced unexpected multihash error: {message}"
        );
    }
}

#[test]
fn crypto_multihash_helpers_use_checked_formatters() {
    let seed = vec![0x5A; 32];
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("fixture seed keypair");
    let (_, public_payload) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");
    let expected_public = keypair
        .public_key()
        .try_to_multihash_string()
        .expect("checked public-key multihash");
    let expected_private = ExposedPrivateKey(keypair.private_key().clone())
        .try_to_multihash_string()
        .expect("checked private-key multihash");
    let (_, private_payload) = keypair.private_key().to_bytes();

    assert_eq!(
        crypto_public_key_multihash(
            "ed25519".to_owned(),
            Uint8Array::from(public_payload.to_vec()),
        )
        .expect("format public key multihash"),
        expected_public
    );
    assert_eq!(
        crypto_private_key_multihash("ed25519".to_owned(), Uint8Array::from(private_payload),)
            .expect("format private key multihash"),
        expected_private
    );
}

#[test]
fn sm2_fixture_from_seed_uses_checked_public_key_formatters() {
    let distid = "js-sm2-fixture".to_owned();
    let seed = b"js-sm2-fixture-seed".to_vec();
    let message = b"js-sm2-fixture-message".to_vec();
    let fixture = sm2_fixture_from_seed(
        distid.clone(),
        Uint8Array::from(seed.clone()),
        Uint8Array::from(message),
    )
    .expect("build SM2 fixture");

    let private = Sm2PrivateKey::from_seed(&distid, &seed).expect("derive SM2 key");
    let public_bytes = private.public_key().to_sec1_bytes(false);
    let payload =
        encode_sm2_public_key_payload(&distid, &public_bytes).expect("SM2 public payload");
    let public_key = PublicKey::from_bytes(Algorithm::Sm2, &payload).expect("SM2 public key");

    assert_eq!(
        fixture.public_key_multihash,
        public_key
            .try_to_multihash_string()
            .expect("checked SM2 public-key multihash")
    );
    assert_eq!(
        fixture.public_key_prefixed,
        public_key
            .try_to_prefixed_string()
            .expect("checked SM2 public-key prefixed multihash")
    );
}

#[test]
fn sm2_sign_uses_checked_signing_and_verifies() {
    let distid = "js-sm2-checked-signing".to_owned();
    let private =
        Sm2PrivateKey::from_seed(&distid, b"js-sm2-checked-signing-seed").expect("SM2 key");
    let message = b"js-host SM2 checked signing";

    let signature = sm2_sign(
        Uint8Array::from(private.secret_bytes().to_vec()),
        Uint8Array::from(message.to_vec()),
        Some(distid.clone()),
    )
    .expect("checked SM2 signing");

    let verified = sm2_verify(
        Uint8Array::from(private.public_key().to_sec1_bytes(false)),
        Uint8Array::from(message.to_vec()),
        Uint8Array::from(signature.as_ref().to_vec()),
        Some(distid),
    )
    .expect("SM2 verify");
    assert!(verified);
}

#[test]
fn sm2_verify_rejects_zero_scalar_signature_material() {
    let distid = "js-sm2-zero-scalar-signature".to_owned();
    let private = Sm2PrivateKey::from_seed(&distid, b"js-sm2-zero-scalar-seed").expect("SM2 key");
    let public_key = private.public_key().to_sec1_bytes(false);
    let message = b"js-host SM2 zero-scalar signature";

    let mut zero_r = [0u8; SM2_SIGNATURE_LENGTH];
    zero_r[SM2_SIGNATURE_LENGTH - 1] = 1;
    let mut zero_s = [0u8; SM2_SIGNATURE_LENGTH];
    zero_s[31] = 1;

    for (label, signature) in [
        ("all-zero", [0u8; SM2_SIGNATURE_LENGTH]),
        ("zero-r", zero_r),
        ("zero-s", zero_s),
    ] {
        let err = sm2_verify(
            Uint8Array::from(public_key.clone()),
            Uint8Array::from(message.to_vec()),
            Uint8Array::from(signature.to_vec()),
            Some(distid.clone()),
        )
        .expect_err("zero-scalar SM2 signature must fail before verification");

        assert!(
            err.to_string().contains("SM2 signature"),
            "{label} signature produced unexpected error: {err}"
        );
    }
}

#[test]
fn alias_proof_fixture_uses_checked_council_signer_payload() {
    let fixture = sorafs_alias_proof_fixture(Some(JsAliasProofFixtureOptions {
        generated_at_unix: Some(10),
        expires_at_unix: Some(20),
        ..Default::default()
    }))
    .expect("build alias proof fixture");
    let proof_bytes = BASE64
        .decode(fixture.proof_b64.as_bytes())
        .expect("decode proof fixture");
    let bundle = decode_alias_proof(&proof_bytes).expect("decode alias proof");
    let keypair = KeyPair::from_private_key(
        PrivateKey::from_bytes(Algorithm::Ed25519, &[0x55; 32]).expect("seeded key"),
    )
    .expect("derive keypair");
    let (_, expected_signer) = keypair
        .public_key()
        .try_to_bytes()
        .expect("checked public-key payload");

    assert_eq!(bundle.council_signatures.len(), 1);
    assert_eq!(
        bundle.council_signatures[0].signer.as_slice(),
        expected_signer
    );
}

fn sample_hash(byte: u8) -> [u8; Hash::LENGTH] {
    let mut buf = [byte; Hash::LENGTH];
    buf[buf.len() - 1] |= 1;
    buf
}

fn sample_account(_domain: &str) -> AccountId {
    let keypair = KeyPair::random();
    AccountId::new(keypair.public_key().clone())
}

fn cast_plain_ballot_json(owner: &AccountId, amount: json::Value) -> json::Value {
    let mut fields = json::Map::new();
    fields.insert(
        "referendum_id".to_owned(),
        json::Value::String("ref-plain".to_owned()),
    );
    fields.insert(
        "owner".to_owned(),
        json::to_value(owner).expect("serialize ballot owner"),
    );
    fields.insert("amount".to_owned(), amount);
    fields.insert(
        "duration_blocks".to_owned(),
        json::to_value(&42_u64).expect("serialize ballot duration"),
    );
    fields.insert(
        "direction".to_owned(),
        json::to_value(&1_u8).expect("serialize ballot direction"),
    );
    json::Value::Object(json::Map::from_iter([(
        "CastPlainBallot".to_owned(),
        json::Value::Object(fields),
    )]))
}

fn account_json_literal(account: &AccountId) -> String {
    json::to_value(account)
        .expect("serialize account id")
        .as_str()
        .expect("account id json literal should be string")
        .to_owned()
}

fn register_citizen_json(owner: &AccountId, amount: json::Value) -> json::Value {
    json::Value::Object(json::Map::from_iter([(
        "RegisterCitizen".to_owned(),
        json::Value::Object(json::Map::from_iter([
            (
                "owner".to_owned(),
                json::Value::String(account_json_literal(owner)),
            ),
            ("amount".to_owned(), amount),
        ])),
    )]))
}

fn canonical_owner_literal(_domain: &str) -> String {
    account_json_literal(&sample_account("wonderland"))
}

fn noncanonical_owner_literal(domain: &str) -> String {
    let account = sample_account(domain);
    format!("{}@{domain}", account_json_literal(&account))
}

fn sample_rwa_id(domain: &str, byte: u8) -> RwaId {
    RwaId::generated(
        DomainId::try_new(domain, "universal").expect("valid domain id"),
        Hash::prehashed(sample_hash(byte)),
    )
}

fn sample_kaigi_id(domain: &str, call_name: &str) -> KaigiId {
    let domain_id = DomainId::try_new(domain, "universal").expect("valid domain id");
    let call = Name::from_str(call_name).expect("valid kaigi name");
    KaigiId::new(domain_id, call)
}

fn sample_agenda_proposal() -> AgendaProposalV1 {
    AgendaProposalV1 {
        version: 1,
        proposal_id: "AC-2026-001".to_owned(),
        submitted_at_unix_ms: 1_770_000_000_000,
        language: "en".to_owned(),
        action: AgendaProposalAction::AddToDenylist,
        summary: AgendaProposalSummary {
            title: "Blacklist proposal for bafy-test".to_owned(),
            motivation: "Evidence review requested for the published CID.".to_owned(),
            expected_impact:
                "Participating gateways would restrict delivery while the case is reviewed."
                    .to_owned(),
        },
        tags: vec!["spam".to_owned()],
        targets: vec![AgendaProposalTarget {
            label: "bafy-test".to_owned(),
            hash_family: "sorafs-root-cid".to_owned(),
            hash_hex: "11".repeat(32),
            reason: "spam moderation report".to_owned(),
        }],
        evidence: vec![AgendaEvidenceAttachment {
            kind: AgendaEvidenceKind::Url,
            uri: "https://example.invalid/case/1".to_owned(),
            digest_blake3_hex: Some("22".repeat(32)),
            description: Some("Captured gateway evidence".to_owned()),
        }],
        submitter: AgendaProposalSubmitter {
            name: "Explorer Moderator".to_owned(),
            contact: "moderation@example.invalid".to_owned(),
            organization: Some("Sora Ops".to_owned()),
            pgp_fingerprint: None,
        },
        duplicates: vec!["AC-2025-014".to_owned()],
    }
}

fn sample_taikai_cache_options() -> JsTaikaiCacheConfig {
    JsTaikaiCacheConfig {
        hot_capacity_bytes: JsU64(8_388_608),
        hot_retention_secs: JsU64(45),
        warm_capacity_bytes: JsU64(33_554_432),
        warm_retention_secs: JsU64(180),
        cold_capacity_bytes: JsU64(268_435_456),
        cold_retention_secs: JsU64(3_600),
        qos: JsTaikaiQosConfig {
            priority_rate_bps: JsU64(83_886_080),
            standard_rate_bps: JsU64(41_943_040),
            bulk_rate_bps: JsU64(12_582_912),
            burst_multiplier: 4,
        },
        reliability: None,
    }
}

#[test]
fn gateway_options_apply_taikai_cache_config() {
    let mut config = OrchestratorConfig::default();
    let opts = JsGatewayFetchOptions {
        taikai_cache: Some(sample_taikai_cache_options()),
        ..Default::default()
    };
    apply_gateway_options(&mut config, &opts).expect("taikai cache applies");
    let cache = config.taikai_cache.expect("cache configured");
    assert_eq!(cache.hot_capacity_bytes, 8_388_608);
    assert_eq!(cache.cold_retention.as_secs(), 3_600);
    assert_eq!(cache.qos.burst_multiplier, 4);
}

#[test]
fn gateway_policy_block_uses_canonical_compliance_evidence_only() {
    let value = attempt_failure_to_value(AttemptFailure::Provider {
        message: "blocked".to_owned(),
        policy_block: Some(multi_fetch::PolicyBlockEvidence {
            observed_status: "451".parse().expect("valid HTTP status"),
            code: "gateway_compliance_denied".to_owned(),
            source: "legal_safety_hold".to_owned(),
            catalog_digest_hex: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_owned(),
        }),
    });
    let policy = value
        .get("policyBlock")
        .and_then(Value::as_object)
        .expect("policy block object");

    assert_eq!(policy.len(), 4);
    assert_eq!(
        policy.get("observedStatus").and_then(Value::as_u64),
        Some(451)
    );
    assert_eq!(
        policy.get("code").and_then(Value::as_str),
        Some("gateway_compliance_denied")
    );
    assert_eq!(
        policy.get("source").and_then(Value::as_str),
        Some("legal_safety_hold")
    );
    assert_eq!(
        policy.get("catalogDigestHex").and_then(Value::as_str),
        Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
    );
    for removed in [
        "canonicalStatus",
        "cacheVersion",
        "denylistVersion",
        "proofTokenPresent",
        "message",
    ] {
        assert!(
            !policy.contains_key(removed),
            "removed policy evidence field `{removed}` must stay absent"
        );
    }
}

#[test]
fn taikai_cache_validation_rejects_invalid_values() {
    let mut config = OrchestratorConfig::default();
    let mut invalid = sample_taikai_cache_options();
    invalid.qos.burst_multiplier = 0;
    let opts = JsGatewayFetchOptions {
        taikai_cache: Some(invalid),
        ..Default::default()
    };
    let err = apply_gateway_options(&mut config, &opts).expect_err("burst multiplier validation");
    assert!(
        err.to_string().contains("burstMultiplier"),
        "unexpected error: {err}"
    );
}

fn make_stream_token_b64(
    manifest_id_hex: &str,
    provider_id_hex: &str,
    profile: &str,
    max_streams: u16,
) -> String {
    let mut provider_id = [0u8; 32];
    provider_id.copy_from_slice(&hex::decode(provider_id_hex).expect("decode provider identifier"));
    let body = StreamTokenBodyV1 {
        token_id: "01TESTTOKEN0000000000000000".to_string(),
        manifest_cid: hex::decode(manifest_id_hex).expect("decode manifest id"),
        provider_id,
        profile_handle: profile.to_string(),
        max_streams,
        ttl_epoch: 9_999_999_999,
        rate_limit_bytes: 8 * 1024 * 1024,
        issued_at: 1_735_000_000,
        requests_per_minute: 120,
        token_pk_version: 1,
    };
    let signing_key = KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519)
        .expect("derive deterministic stream-token signing key");
    let signing_payload = body
        .signing_payload_bytes()
        .expect("encode stream-token signing payload");
    let signature =
        Signature::try_new(signing_key.private_key(), &signing_payload).expect("sign stream token");
    let token = StreamTokenV1 {
        body,
        signature: signature.payload().to_vec(),
    };
    let bytes = norito::to_bytes(&token).expect("encode stream token");
    BASE64.encode(bytes)
}

fn da_fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/da/reconstruct/rs_parity_v1")
        .join(name)
}

fn load_da_manifest_fixture() -> Vec<u8> {
    let hex_str =
        fs::read_to_string(da_fixture_path("manifest.norito.hex")).expect("read manifest hex");
    hex::decode(hex_str.trim()).expect("decode manifest hex")
}

fn load_da_payload_fixture() -> Vec<u8> {
    fs::read(da_fixture_path("payload.bin")).expect("read payload fixture")
}

#[test]
fn da_fixtures_are_readable() {
    let manifest = load_da_manifest_fixture();
    assert!(
        !manifest.is_empty(),
        "DA manifest fixture should not be empty"
    );
    let payload = load_da_payload_fixture();
    assert!(
        !payload.is_empty(),
        "DA payload fixture should not be empty"
    );
}

fn empty_gateway_options() -> JsGatewayFetchOptions {
    JsGatewayFetchOptions {
        manifest_envelope_b64: None,
        manifest_cid_hex: None,
        cache_version: None,
        client_id: None,
        telemetry_region: None,
        rollout_phase: None,
        max_peers: None,
        retry_budget: None,
        transport_policy: None,
        anonymity_policy: None,
        write_mode: None,
        local_proxy: None,
        taikai_cache: None,
        scoreboard_out_path: None,
        scoreboard_now_unix_secs: None,
        scoreboard_telemetry_label: None,
        scoreboard_allow_implicit_metadata: None,
        allow_single_source_fallback: None,
    }
}

#[test]
fn gateway_rollout_phase_updates_default_anonymity() {
    let mut config = OrchestratorConfig {
        anonymity_policy: AnonymityPolicy::StrictPq,
        ..OrchestratorConfig::default()
    };
    assert!(config.anonymity_policy_override.is_none());

    let mut opts = empty_gateway_options();
    opts.rollout_phase = Some("ramp".to_string());
    apply_gateway_options(&mut config, &opts).expect("apply rollout phase");

    assert_eq!(config.rollout_phase, RolloutPhase::Ramp);
    assert_eq!(
        config.anonymity_policy,
        RolloutPhase::Ramp.default_anonymity_policy()
    );
    assert!(config.anonymity_policy_override.is_none());
}

#[test]
fn gateway_rollout_phase_respects_anonymity_override() {
    let mut config = OrchestratorConfig {
        anonymity_policy: AnonymityPolicy::StrictPq,
        anonymity_policy_override: Some(AnonymityPolicy::StrictPq),
        ..OrchestratorConfig::default()
    };

    let mut opts = empty_gateway_options();
    opts.rollout_phase = Some("canary".to_string());
    apply_gateway_options(&mut config, &opts).expect("apply rollout phase");

    assert_eq!(config.rollout_phase, RolloutPhase::Canary);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::StrictPq);
    assert_eq!(
        config.anonymity_policy_override,
        Some(AnonymityPolicy::StrictPq)
    );
}

#[test]
fn gateway_retry_budget_zero_disables_cap() {
    let mut config = OrchestratorConfig::default();
    let mut opts = empty_gateway_options();
    opts.retry_budget = Some(0);
    apply_gateway_options(&mut config, &opts).expect("apply retry budget");

    assert!(config.fetch.per_chunk_retry_limit.is_none());
}

#[test]
fn gateway_retry_budget_sets_positive_limit() {
    let mut config = OrchestratorConfig::default();
    let mut opts = empty_gateway_options();
    opts.retry_budget = Some(3);
    apply_gateway_options(&mut config, &opts).expect("apply retry budget");
    assert_eq!(config.fetch.per_chunk_retry_limit, Some(3));
}

#[test]
fn gateway_write_mode_parses_upload_hint() {
    let mut config = OrchestratorConfig::default();
    let mut opts = empty_gateway_options();
    opts.write_mode = Some("upload-pq-only".to_string());
    apply_gateway_options(&mut config, &opts).expect("apply write mode");
    assert_eq!(config.write_mode, WriteModeHint::UploadPqOnly);
}

#[test]
fn gateway_policy_options_accept_exact_v1_labels() {
    let mut config = OrchestratorConfig::default();
    let mut opts = empty_gateway_options();
    opts.rollout_phase = Some("default".to_string());
    opts.transport_policy = Some("direct-only".to_string());
    opts.anonymity_policy = Some("anon-strict-pq".to_string());
    opts.write_mode = Some("read-only".to_string());

    apply_gateway_options(&mut config, &opts).expect("apply exact V1 policy labels");

    assert_eq!(config.rollout_phase, RolloutPhase::Default);
    assert_eq!(config.transport_policy, TransportPolicy::DirectOnly);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::StrictPq);
    assert_eq!(
        config.anonymity_policy_override,
        Some(AnonymityPolicy::StrictPq)
    );
    assert_eq!(config.write_mode, WriteModeHint::ReadOnly);
}

#[test]
fn gateway_policy_options_reject_all_noncanonical_labels() {
    for alias in [
        "stage_a", "stage-a", "stagea", "stage_b", "stage-b", "stageb", "stage_c", "stage-c",
        "stagec", "ga", "CANARY", "Ramp", "DEFAULT", " canary", "canary ", "", "unknown",
    ] {
        let mut config = OrchestratorConfig::default();
        let mut opts = empty_gateway_options();
        opts.rollout_phase = Some(alias.to_string());
        let error = apply_gateway_options(&mut config, &opts)
            .expect_err("rollout aliases must fail closed");
        assert!(
            error.to_string().contains("rolloutPhase must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
    for alias in [
        "soranet_first",
        "soranet_strict",
        "soranet_only",
        "soranet-only",
        "direct_only",
        "SORANET-FIRST",
        "Soranet-Strict",
        "DIRECT-ONLY",
        " soranet-first",
        "soranet-first ",
        "",
        "unknown",
    ] {
        let mut config = OrchestratorConfig::default();
        let mut opts = empty_gateway_options();
        opts.transport_policy = Some(alias.to_string());
        let error = apply_gateway_options(&mut config, &opts)
            .expect_err("transport aliases must fail closed");
        assert!(
            error.to_string().contains("transportPolicy must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
    for alias in [
        "anon_guard_pq",
        "anon_majority_pq",
        "anon_strict_pq",
        "stage_a",
        "stage-a",
        "stagea",
        "stage_b",
        "stage-b",
        "stageb",
        "stage_c",
        "stage-c",
        "stagec",
        "ANON-GUARD-PQ",
        "Anon-Majority-Pq",
        "ANON-STRICT-PQ",
        " anon-guard-pq",
        "anon-guard-pq ",
        "",
        "unknown",
    ] {
        let mut config = OrchestratorConfig::default();
        let mut opts = empty_gateway_options();
        opts.anonymity_policy = Some(alias.to_string());
        let error = apply_gateway_options(&mut config, &opts)
            .expect_err("anonymity aliases must fail closed");
        assert!(
            error.to_string().contains("anonymityPolicy must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
    for alias in [
        "read_only",
        "upload_pq_only",
        "READ-ONLY",
        "Upload-Pq-Only",
        " read-only",
        "read-only ",
        "",
        "unknown",
    ] {
        let mut config = OrchestratorConfig::default();
        let mut opts = empty_gateway_options();
        opts.write_mode = Some(alias.to_string());
        let error = apply_gateway_options(&mut config, &opts)
            .expect_err("write-mode aliases must fail closed");
        assert!(
            error.to_string().contains("writeMode must be one of"),
            "unexpected rejection for {alias:?}: {error}"
        );
    }
}

#[test]
fn scoreboard_metadata_records_effective_policy_labels() {
    let config = OrchestratorConfig {
        transport_policy: TransportPolicy::SoranetPreferred,
        anonymity_policy: AnonymityPolicy::GuardPq,
        ..OrchestratorConfig::default()
    };
    let metadata = build_scoreboard_metadata_value(
        2,
        2,
        &config,
        ScoreboardMetadataInputs {
            allow_implicit_metadata: false,
            telemetry_label: Some("sdk:js"),
            telemetry_region: Some("iad-prod"),
            gateway_manifest_provided: true,
            gateway_manifest_id: Some("feedface"),
            gateway_manifest_cid: Some("c0ffee"),
            allow_single_source_fallback: false,
        },
    )
    .expect("metadata");
    let map = metadata
        .as_object()
        .expect("scoreboard metadata should be an object");
    assert_eq!(
        map.get("transport_policy").and_then(Value::as_str),
        Some("soranet-first")
    );
    assert_eq!(
        map.get("transport_policy_override")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        map.get("transport_policy_override_label")
            .is_some_and(Value::is_null)
    );
    assert_eq!(
        map.get("anonymity_policy").and_then(Value::as_str),
        Some("anon-guard-pq")
    );
    assert_eq!(
        map.get("anonymity_policy_override")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        map.get("anonymity_policy_override_label")
            .is_some_and(Value::is_null)
    );
    assert_eq!(
        map.get("write_mode").and_then(Value::as_str),
        Some("read-only")
    );
    assert_eq!(
        map.get("write_mode_enforces_pq").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        map.get("gateway_manifest_id").and_then(Value::as_str),
        Some("feedface")
    );
    assert_eq!(
        map.get("gateway_manifest_cid").and_then(Value::as_str),
        Some("c0ffee")
    );
    assert_eq!(
        map.get("telemetry_region").and_then(Value::as_str),
        Some("iad-prod")
    );
}

#[test]
fn scoreboard_metadata_records_policy_overrides() {
    let config = OrchestratorConfig {
        policy_override: PolicyOverride::new(
            Some(TransportPolicy::SoranetStrict),
            Some(AnonymityPolicy::StrictPq),
        ),
        ..OrchestratorConfig::default()
    };
    let metadata = build_scoreboard_metadata_value(
        1,
        1,
        &config,
        ScoreboardMetadataInputs {
            allow_implicit_metadata: true,
            telemetry_label: None,
            telemetry_region: None,
            gateway_manifest_provided: false,
            gateway_manifest_id: None,
            gateway_manifest_cid: None,
            allow_single_source_fallback: true,
        },
    )
    .expect("metadata");
    let map = metadata
        .as_object()
        .expect("scoreboard metadata should be an object");
    assert_eq!(
        map.get("transport_policy").and_then(Value::as_str),
        Some("soranet-strict")
    );
    assert_eq!(
        map.get("transport_policy_override")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        map.get("transport_policy_override_label")
            .and_then(Value::as_str),
        Some("soranet-strict")
    );
    assert_eq!(
        map.get("anonymity_policy").and_then(Value::as_str),
        Some("anon-strict-pq")
    );
    assert_eq!(
        map.get("anonymity_policy_override")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        map.get("anonymity_policy_override_label")
            .and_then(Value::as_str),
        Some("anon-strict-pq")
    );
    assert_eq!(
        map.get("write_mode").and_then(Value::as_str),
        Some("read-only")
    );
    assert_eq!(
        map.get("write_mode_enforces_pq").and_then(Value::as_bool),
        Some(false)
    );
    assert!(map.get("gateway_manifest_id").is_some_and(Value::is_null));
    assert!(map.get("gateway_manifest_cid").is_some_and(Value::is_null));
    assert!(map.get("telemetry_region").is_some_and(Value::is_null));
}

#[test]
fn mint_asset_instruction_json_roundtrip() {
    let account_id = sample_account("wonderland");
    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(asset_definition, account_id.clone());

    let mint_box: MintBox =
        Mint::asset_quantity("10".parse::<Quantity>().expect("valid quantity"), asset_id).into();
    let instruction = InstructionBox::from(mint_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Mint"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn transfer_asset_batch_instruction_json_roundtrip() {
    let source = sample_account("wonderland");
    let destination = sample_account("looking_glass");
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("valid domain"),
        "rose".parse().expect("valid asset name"),
    );
    let batch = TransferAssetBatch::new(vec![iroha_data_model::isi::TransferAssetBatchEntry::new(
        source,
        destination,
        asset_definition,
        "1.25".parse::<Quantity>().expect("valid quantity"),
    )]);
    let instruction = InstructionBox::from(batch);

    let mut json_value =
        instruction_to_json_value(&instruction).expect("serialize batch instruction to json");
    assert!(
        json_value.get("TransferAssetBatch").is_some(),
        "batch instruction JSON must retain its native variant"
    );

    let reconstructed = value_to_instruction(json_value.clone())
        .expect("deserialize batch instruction from native JSON");
    assert_eq!(reconstructed, instruction);

    let malformed = json_value
        .get_mut("TransferAssetBatch")
        .and_then(json::Value::as_object_mut)
        .expect("batch payload object");
    malformed.insert("redirect".to_owned(), json::Value::Bool(true));
    assert!(
        value_to_instruction(json_value).is_err(),
        "batch decoder must reject fields outside the native batch schema"
    );
}

#[test]
fn kaigi_commitment_option_roundtrip() {
    disable_packed_struct_once();
    let mut buf = [0x11u8; Hash::LENGTH];
    buf[buf.len() - 1] |= 1;
    let commitment = KaigiParticipantCommitment {
        commitment: Hash::prehashed(buf),
        alias_tag: Some("alice".to_owned()),
    };
    let option = Some(commitment.clone());
    let bytes = option.encode();
    let mut cursor = Cursor::new(bytes.as_slice());
    let decoded: Option<KaigiParticipantCommitment> =
        NoritoDecode::decode(&mut cursor).expect("decode option bytes");
    assert_eq!(decoded, Some(commitment));
}

#[test]
fn burn_asset_instruction_json_roundtrip() {
    let account_id = sample_account("wonderland");
    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(asset_definition, account_id.clone());

    let burn_box: BurnBox =
        Burn::asset_quantity("5".parse::<Quantity>().expect("valid quantity"), asset_id).into();
    let instruction = InstructionBox::from(burn_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Burn"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn custom_instruction_json_roundtrip() {
    let account = sample_account("wonderland");
    let mut propose = json::Map::new();
    propose.insert(
        "account".to_owned(),
        json::Value::String(account_json_literal(&account)),
    );
    propose.insert(
        "instructions".to_owned(),
        json::Value::Array(vec![norito_json!({
            "Log": "hello-custom"
        })]),
    );
    propose.insert(
        "transaction_ttl_ms".to_owned(),
        json::Value::Number(json::Number::from(30_000_u64)),
    );
    let mut payload = json::Map::new();
    payload.insert("Propose".to_owned(), json::Value::Object(propose));
    let instruction_json = custom_json_value(json::Value::Object(payload));

    let instruction =
        value_to_instruction(instruction_json.clone()).expect("parse Custom instruction");
    assert!(
        instruction
            .as_any()
            .downcast_ref::<CustomInstruction>()
            .is_some(),
        "instruction must decode as CustomInstruction"
    );

    let rendered =
        instruction_to_json_value(&instruction).expect("render custom instruction to JSON");
    assert_eq!(rendered, instruction_json);
}

#[test]
fn multisig_alias_payloads_decode_as_custom_instruction() {
    let account = sample_account("wonderland");
    let account_literal = account_json_literal(&account);

    let mut propose_fields = json::Map::new();
    propose_fields.insert(
        "account".to_owned(),
        json::Value::String(account_literal.clone()),
    );
    propose_fields.insert(
        "instructions".to_owned(),
        json::Value::Array(vec![norito_json!({
            "Log": "multisig-propose"
        })]),
    );
    let mut propose_outer = json::Map::new();
    propose_outer.insert(
        "MultisigPropose".to_owned(),
        json::Value::Object(propose_fields),
    );
    let propose_instruction = value_to_instruction(json::Value::Object(propose_outer))
        .expect("parse MultisigPropose alias");
    let propose_rendered =
        instruction_to_json_value(&propose_instruction).expect("render MultisigPropose alias");
    assert!(
        propose_rendered
            .get("Custom")
            .and_then(|value| value.get("payload"))
            .and_then(|value| value.get("Propose"))
            .is_some(),
        "MultisigPropose alias must map to Custom.payload.Propose"
    );

    let mut cancel_fields = json::Map::new();
    cancel_fields.insert(
        "account".to_owned(),
        json::Value::String(account_literal.clone()),
    );
    cancel_fields.insert(
        "instructions_hash".to_owned(),
        json::Value::String(hash_literal(0xBB)),
    );
    let mut cancel_outer = json::Map::new();
    cancel_outer.insert(
        "MultisigCancel".to_owned(),
        json::Value::Object(cancel_fields),
    );
    let cancel_instruction = value_to_instruction(json::Value::Object(cancel_outer))
        .expect("parse MultisigCancel alias");
    let cancel_rendered =
        instruction_to_json_value(&cancel_instruction).expect("render MultisigCancel alias");
    assert!(
        cancel_rendered
            .get("Custom")
            .and_then(|value| value.get("payload"))
            .and_then(|value| value.get("Cancel"))
            .and_then(|value| value.get("instructions_hash"))
            .is_some(),
        "MultisigCancel alias must map to Custom.payload.Cancel"
    );

    let mut approve_fields = json::Map::new();
    approve_fields.insert("account".to_owned(), json::Value::String(account_literal));
    approve_fields.insert(
        "instructions_hash".to_owned(),
        json::Value::String(hash_literal(0xCC)),
    );
    let mut multisig_payload = json::Map::new();
    multisig_payload.insert("Approve".to_owned(), json::Value::Object(approve_fields));
    let mut approve_outer = json::Map::new();
    approve_outer.insert("Multisig".to_owned(), json::Value::Object(multisig_payload));
    let approve_instruction =
        value_to_instruction(json::Value::Object(approve_outer)).expect("parse Multisig alias");
    let approve_rendered =
        instruction_to_json_value(&approve_instruction).expect("render Multisig alias");
    assert!(
        approve_rendered
            .get("Custom")
            .and_then(|value| value.get("payload"))
            .and_then(|value| value.get("Approve"))
            .is_some(),
        "Multisig alias must map to Custom.payload.Approve"
    );
}

#[test]
fn sorafs_multi_fetch_local_executes_plan() {
    let tempdir = tempdir().expect("tempdir");
    let payload: Vec<u8> = (0..(6 * 1024_usize))
        .map(|idx| u8::try_from(idx % 241).expect("modulo fits in u8"))
        .collect();
    let alpha_path = tempdir.path().join("alpha.bin");
    let beta_path = tempdir.path().join("beta.bin");
    fs::write(&alpha_path, &payload).expect("write alpha payload");
    fs::write(&beta_path, &payload).expect("write beta payload");

    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let plan_json = chunk_fetch_plan_to_string(&plan).expect("serialize plan");

    let providers = vec![
        JsLocalProviderSpec {
            name: "alpha".to_owned(),
            path: alpha_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: None,
        },
        JsLocalProviderSpec {
            name: "beta".to_owned(),
            path: beta_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: None,
        },
    ];

    let result = sorafs_multi_fetch_local(
        plan_json,
        providers,
        Some(JsMultiFetchOptions {
            max_peers: Some(1),
            ..Default::default()
        }),
    )
    .expect("multi-fetch succeeds");

    assert_eq!(
        result.chunk_count as usize,
        plan.try_chunk_fetch_specs().expect("valid CAR plan").len()
    );
    assert_eq!(result.provider_reports.len(), 1);
    assert_eq!(result.provider_reports[0].provider, "alpha");
    assert_eq!(result.provider_reports[0].failures, 0);
    assert!(!result.provider_reports[0].disabled);

    assert_eq!(
        result.chunk_receipts.len(),
        plan.try_chunk_fetch_specs().expect("valid CAR plan").len()
    );
    assert!(
        result
            .chunk_receipts
            .iter()
            .all(|receipt| receipt.provider == "alpha")
    );

    let payload_bytes = result.payload.to_vec();
    assert_eq!(payload_bytes, payload);
}
