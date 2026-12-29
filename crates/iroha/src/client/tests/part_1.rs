use std::{
    collections::HashMap,
    fs,
    num::NonZeroU64,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::Engine as _;
use iroha_crypto::{Algorithm, Hash, HashOf, Signature};
use iroha_data_model::{
    account::AccountAddress,
    alias_setup::{
        AccountAliasName, AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1,
        AliasAutoRenewPlanRequestV1, AliasFramedInstructionV1, AliasIntentV1,
        AliasLeaseAcquisitionV1, AliasLeaseQuoteV1, AliasLeaseRenewPlanRequestV1,
        AliasLifecycleOperationV1, AliasLifecyclePlanDispositionV1,
        AliasLifecycleTransactionPlanBodyV1, AliasLifecycleTransactionPlanV1, AliasPlanAnchorV1,
        AliasPlanDispositionV1, AliasPlanResourceV1, AliasQuoteGuardV1, AliasSetupPlanRequestV1,
        AliasTargetV1, AliasTransactionPlanBodyV1, AliasTransactionPlanV1, ResolvedAccountAliasV1,
    },
    asset::AssetDefinitionId,
    block::{
        BlockHeader,
        consensus::{
            CertPhase, LaneBlockCommitment, LaneLiquidityProfile, LaneSettlementReceipt,
            LaneSwapMetadata, LaneVolatilityClass, NativeAmxReceipt, PERMISSIONED_TAG,
            SumeragiAutonomousLaneExecution, SumeragiAutonomousLaneExecutionStage,
            SumeragiAutonomousLaneExecutionStuckReason, SumeragiPipelineExecutionStatus,
            SumeragiQcEntry, SumeragiQcSnapshot,
        },
        consensus_v2::{
            ConsensusMode, DualQuorum, HeightContextId, PROTOCOL_VERSION, SumeragiV2BodyState,
            SumeragiV2HeightContextStatus, SumeragiV2LivenessStatus, SumeragiV2Status,
            SumeragiV2StatusPhase,
        },
    },
    bridge::{BridgeProof, BridgeProofPayload, BridgeProofRange},
    consensus::{Qc, QcAggregate, VALIDATOR_SET_HASH_VERSION_V1, default_chain_order_hash},
    da::{
        commitment::{
            DaCommitmentBundle, DaCommitmentLocation, DaCommitmentProof, DaCommitmentRecord,
            DaCommitmentWithLocation, DaProofPolicyBundle, DaProofScheme,
        },
        ingest::DaStripeLayout,
        manifest::{ChunkCommitment, ChunkRole, DaManifestV1},
        pin_intent::{DaPinIntent, DaPinIntentBundle, DaPinIntentProof, DaPinIntentWithLocation},
        types::{
            BlobClass, BlobCodec, BlobDigest, ChunkDigest, DaRentQuote, ErasureProfile,
            ExtraMetadata, RetentionPolicy, StorageTicketId,
        },
    },
    domain::DomainId,
    isi::{
        alias_setup::{ConfigureAliasAutoRenew, EnsureAlias, RenewAliasLease},
        bridge::SubmitBridgeProof,
    },
    nexus::{DataSpaceId, LaneCatalog, LaneId, LaneLifecycleStatusV1, LaneRelayEnvelope},
    peer::PeerId,
    privacy::{
        PRIVACY_CAPABILITY_SNAPSHOT_VERSION_V1, PrivacyCapabilityRowV1,
        PrivacyCapabilitySnapshotV1, PrivacyCompiledProfileResultV1,
        PrivacyCompiledProfileUnavailableReasonV1, PrivacyConsensusPolicyV1, PrivacyProtocolIdV1,
    },
    sorafs::{
        moderation::{
            SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1,
            SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1,
            SORAFS_MODERATION_BALLOT_REVEAL_VERSION_V1, SoraFsModerationBallotCommitV1,
            SoraFsModerationBallotContextV1, SoraFsModerationBallotRevealV1,
            SoraFsModerationVoteChoice,
        },
        pin_registry::ManifestDigest,
    },
};
use iroha_test_samples::{ALICE_ID, gen_account_in};
use iroha_version::codec::DecodeVersioned;
use sorafs_car::{
    fetch_plan::try_chunk_fetch_plan_to_json,
    multi_fetch::{ChunkReceipt, FetchOutcome, FetchProvider, ProviderReport},
};
use sorafs_orchestrator::{PolicyReport, PolicyStatus, prelude::ChunkStore};
use tempfile::tempdir;

use super::{
    default_alias_policy,
    evidence_http_tests::{
        SnapshotStore, assert_single_accept_header, base_url, client_with_base_url, empty_response,
        json_response, respond_with, with_mock_http, with_mock_sorafs_fetch,
    },
    *,
};
use crate::http::ws::conn_flow::Events as _;
use crate::http_default::RequestSnapshot;
use crate::{
    config::{BasicAuth, Config},
    da::PDP_COMMITMENT_HEADER,
    http::{Method as HttpMethod, Response as HttpResponse, StatusCode},
    secrecy::SecretString,
};

#[path = "../appeal_finance.rs"]
mod appeal_finance;

const LOGIN: &str = "mad_hatter";
const PASSWORD: &str = "ilovetea";
// `mad_hatter:ilovetea` encoded with base64
const ENCRYPTED_CREDENTIALS: &str = "bWFkX2hhdHRlcjppbG92ZXRlYQ==";
const TEST_WORKER_I105: &str = "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE";
const TEST_AUDITOR_I105: &str = "sorauﾛ1PaQｽGh1ｴ6pAﾜnqｸfJuｿMﾑVqﾏvQﾐﾚｼｾﾋaﾈｳﾊc1ｺﾊ1GGM2D";

fn validation_fee_plain_ballot_draft_fixture() -> (
    String,
    ValidationFeePlainBallotDraftRequestV1,
    ValidationFeePlainBallotDraftResponseV1,
) {
    let proposal_id = "11".repeat(32);
    let request = ValidationFeePlainBallotDraftRequestV1 {
        version: VALIDATION_FEE_PROPOSAL_API_VERSION_V1,
        owner: ALICE_ID.clone(),
        direction: ValidationFeePlainBallotDirectionV1::Nay,
    };
    let ballot = iroha_data_model::isi::governance::CastPlainBallot {
        referendum_id: proposal_id.clone(),
        owner: request.owner.clone(),
        amount: 150_u64.into(),
        duration_blocks: 3_600,
        direction: request.direction.native_code(),
    };
    let instruction: InstructionBox = ballot.into();
    let (wire_id, payload) = iroha_data_model::isi::framed_instruction_payload(&instruction)
        .expect("registered CastPlainBallot instruction");
    let response = ValidationFeePlainBallotDraftResponseV1 {
        version: VALIDATION_FEE_PROPOSAL_API_VERSION_V1,
        proposal_id: proposal_id.clone(),
        owner: request.owner.clone(),
        amount: "150".to_owned(),
        duration_blocks: "3600".to_owned(),
        direction: request.direction,
        tx_instructions: vec![ValidationFeeProposalInstructionDraftV1 {
            wire_id: wire_id.to_owned(),
            payload_hex: hex::encode(payload),
        }],
    };
    (proposal_id, request, response)
}

#[test]
fn validation_fee_plain_ballot_draft_client_uses_typed_route_and_exact_body() {
    let (proposal_id, request, expected) = validation_fee_plain_ballot_draft_fixture();
    let response_json =
        norito::json::to_json(&expected).expect("encode exact PLAIN ballot response");
    let response = json_response(StatusCode::OK, &response_json);
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let actual = with_mock_http(respond_with(&store, response), || {
        client_with_base_url(base_url())
            .post_validation_fee_plain_ballot_draft(&proposal_id, &request)
    })
    .expect("typed PLAIN ballot draft");
    assert_eq!(actual, expected);

    let snapshot = store.lock().expect("snapshot lock")[0].clone();
    assert_route(
        &snapshot,
        HttpMethod::POST,
        &format!("/v1/validation-fee/proposals/{proposal_id}/plain-ballot/draft"),
    );
    assert_eq!(snapshot.url.query(), None);
    assert_response_bound(&snapshot, VALIDATION_FEE_JSON_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
    let submitted: ValidationFeePlainBallotDraftRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("decode exact draft request");
    assert_eq!(submitted, request);
}

#[test]
fn validation_fee_plain_ballot_draft_rejects_response_substitution() {
    let (proposal_id, request, response) = validation_fee_plain_ballot_draft_fixture();
    validate_validation_fee_plain_ballot_draft_response(&response, &proposal_id, &request)
        .expect("exact response");

    let mut candidate = response.clone();
    candidate.amount = "151".to_owned();
    assert!(
        validate_validation_fee_plain_ballot_draft_response(&candidate, &proposal_id, &request)
            .is_err()
    );

    candidate = response.clone();
    candidate.duration_blocks = "03600".to_owned();
    assert!(
        validate_validation_fee_plain_ballot_draft_response(&candidate, &proposal_id, &request)
            .is_err()
    );

    candidate = response.clone();
    candidate.direction = ValidationFeePlainBallotDirectionV1::Aye;
    assert!(
        validate_validation_fee_plain_ballot_draft_response(&candidate, &proposal_id, &request)
            .is_err()
    );

    candidate = response;
    candidate.tx_instructions[0].payload_hex.push('0');
    assert!(
        validate_validation_fee_plain_ballot_draft_response(&candidate, &proposal_id, &request)
            .is_err()
    );
}

#[test]
fn validation_fee_governance_integer_strings_are_canonical_and_full_width() {
    assert_eq!(
        parse_canonical_validation_fee_u64("18446744073709551615", "test_u64",)
            .expect("u64 maximum"),
        u64::MAX
    );
    assert_eq!(
            parse_canonical_validation_fee_u128(
                "340282366920938463463374607431768211455",
                "test_u128",
            )
            .expect("u128 maximum"),
            u128::MAX
        );
    for invalid in ["", "00", "01", "+1", "-1", "1.0", "18446744073709551616"] {
        assert!(
            parse_canonical_validation_fee_u64(invalid, "test_u64").is_err(),
            "accepted non-canonical or out-of-range u64 {invalid:?}",
        );
    }

    let numeric_order = [(2_u64, "later-id"), (10_u64, "earlier-id")];
    assert!(
        !numeric_order.windows(2).any(|pair| pair[0] > pair[1]),
        "proposal height ordering must be numeric rather than lexicographic",
    );
}

#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SharedAccountOnboardingReceiptVector {
    name: String,
    domain: String,
    canonical_body_norito_hex: String,
    canonical_plan_hash_hex: String,
    authority: String,
    signature_hex: String,
    receipt_json: AccountOnboardingPlanReceiptV1,
}

#[derive(JsonDeserialize)]
struct SharedAliasSetupOnboardingFixture {
    account_onboarding_receipt_vector: SharedAccountOnboardingReceiptVector,
}

fn deterministic_account_onboarding_receipt_vector() -> SharedAccountOnboardingReceiptVector {
    use norito::codec::Encode as _;

    let target_signer = KeyPair::try_from_seed(vec![0x22; 32], Algorithm::Ed25519)
        .expect("derive deterministic onboarding target");
    let target_account = AccountId::new(target_signer.public_key().clone());
    let onboarding_signer = KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519)
        .expect("derive deterministic onboarding authority");
    let authority = AccountId::new(onboarding_signer.public_key().clone());
    let request = AccountOnboardingPlanRequestV1::try_new(
        "merchant@banka.paynet",
        &target_account,
        Vec::new(),
    )
    .expect("canonical deterministic onboarding request");
    let alias = ResolvedAccountAliasV1::new(
        request
            .alias
            .parse::<AccountAliasName>()
            .expect("deterministic onboarding alias"),
        DataSpaceId::new(7),
    );
    let intent = AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias: alias.clone(),
        target_account,
        provision: AccountProvisionV1::Create,
        role: AccountAliasRoleV1::Primary,
    });
    let guard = AliasQuoteGuardV1 {
        expected_policy_version: 2,
        expected_payment_asset: "4rPeAP6jAjiLVZThZYwwPRBuQagt"
            .parse()
            .expect("deterministic onboarding payment asset"),
        max_amount: 3_u64.into(),
        valid_until_ms: 50_000,
    };
    let acquisition = AliasLeaseAcquisitionV1::new(1, None);
    let ensure: InstructionBox =
        EnsureAlias::new(intent.clone(), acquisition, guard.clone()).into();
    let (wire_id, framed_payload) = iroha_data_model::isi::framed_instruction_payload(&ensure)
        .expect("registered deterministic onboarding instruction");
    let body = AccountOnboardingPlanBodyV1 {
        version: AccountOnboardingPlanBodyV1::VERSION,
        request,
        authority: authority.clone(),
        chain_id: ChainId::from("alias-fixture-chain"),
        anchor: AliasPlanAnchorV1 {
            block_height: 11,
            block_hash: Hash::new(b"account-onboarding-receipt-fixture-anchor"),
        },
        resource: AliasPlanResourceV1 {
            intent: intent.clone(),
            disposition: AliasPlanDispositionV1::Create,
            quote: Some(AliasLeaseQuoteV1 {
                target: intent.target(),
                pricing_class: 1,
                exact_amount: 3_u64.into(),
                guard: guard.clone(),
                expires_at_ms: 1_000,
                grace_expires_at_ms: 2_000,
                redemption_expires_at_ms: 3_000,
            }),
            instruction_index: Some(0),
        },
        acquisition,
        quote_guard: guard,
        instructions: vec![AliasFramedInstructionV1 {
            wire_id: wire_id.to_owned(),
            framed_payload,
        }],
        owner_auto_renew_instruction: None,
        valid_until_ms: 50_000,
    };
    let body_bytes = body.encode();
    let plan_hash = body.canonical_hash();
    let signature = Signature::try_new(onboarding_signer.private_key(), plan_hash.as_ref())
        .expect("sign deterministic onboarding receipt");
    let receipt = AccountOnboardingPlanReceiptV1 {
        body,
        plan_hash,
        signature,
    };
    SharedAccountOnboardingReceiptVector {
        name: "sponsored_account_alias_create".to_owned(),
        domain: String::from_utf8(ACCOUNT_ONBOARDING_RECEIPT_HASH_DOMAIN_V1.to_vec())
            .expect("onboarding receipt hash domain is UTF-8"),
        canonical_body_norito_hex: hex::encode(body_bytes),
        canonical_plan_hash_hex: hex::encode(receipt.plan_hash.as_ref()),
        authority: authority.to_string(),
        signature_hex: hex::encode_upper(receipt.signature.payload()),
        receipt_json: receipt,
    }
}

#[test]
fn account_onboarding_receipt_with_multisig_authority_fails_closed() {
    let mut receipt = deterministic_account_onboarding_receipt_vector().receipt_json;
    let member = iroha_data_model::account::MultisigMember::new(
        receipt.body.authority.expect_single_signatory().clone(),
        1,
    )
    .expect("valid multisig member");
    let policy = iroha_data_model::account::MultisigPolicy::new(1, vec![member])
        .expect("valid multisig policy");
    receipt.body.authority = AccountId::new_multisig(policy);
    receipt.plan_hash = receipt.body.canonical_hash();

    assert!(!receipt.verify());
}

#[test]
#[ignore = "fixture regeneration helper; the committed vector is checked separately"]
fn print_deterministic_account_onboarding_receipt_vector() {
    let vector = deterministic_account_onboarding_receipt_vector();
    println!(
        "{}",
        norito::json::to_string_pretty(&vector)
            .expect("render deterministic onboarding receipt vector")
    );
}

#[test]
fn shared_account_onboarding_receipt_vector_matches_rust_canonicalization() {
    use norito::codec::Decode as _;

    let fixture: SharedAliasSetupOnboardingFixture = norito::json::from_str(include_str!(
        "../../../../fixtures/norito_rpc/alias_setup_v1/alias_setup_v1.json"
    ))
    .expect("decode shared onboarding receipt fixture");
    let expected = deterministic_account_onboarding_receipt_vector();
    let vector = fixture.account_onboarding_receipt_vector;
    assert_eq!(vector, expected);
    assert_eq!(
        vector.domain.as_bytes(),
        ACCOUNT_ONBOARDING_RECEIPT_HASH_DOMAIN_V1
    );
    let body_bytes =
        hex::decode(&vector.canonical_body_norito_hex).expect("decode onboarding body hex");
    let decoded = AccountOnboardingPlanBodyV1::decode(&mut body_bytes.as_slice())
        .expect("decode canonical onboarding body");
    assert_eq!(decoded, vector.receipt_json.body);
    assert_eq!(
        hex::encode(vector.receipt_json.body.canonical_hash().as_ref()),
        vector.canonical_plan_hash_hex
    );
    assert_eq!(
        vector.authority,
        vector.receipt_json.body.authority.to_string()
    );
    assert_eq!(
        vector.signature_hex,
        hex::encode_upper(vector.receipt_json.signature.payload())
    );
    assert!(vector.receipt_json.verify());
}

fn alias_setup_plan_fixture(client: &Client) -> AliasTransactionPlanV1 {
    let alias = ResolvedAccountAliasV1::new(
        "merchant@banka.paynet"
            .parse::<AccountAliasName>()
            .expect("alias literal"),
        DataSpaceId::new(7),
    );
    let payment_asset = AssetDefinitionId::new(
        DomainId::try_new("assets", "paynet").expect("asset domain"),
        "xor".parse().expect("asset name"),
    );
    let intent = AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias,
        target_account: client.account.clone(),
        provision: AccountProvisionV1::Create,
        role: AccountAliasRoleV1::Primary,
    });
    let guard = AliasQuoteGuardV1 {
        expected_policy_version: 1,
        expected_payment_asset: payment_asset,
        max_amount: 10_u64.into(),
        valid_until_ms: u64::MAX - 1,
    };
    let ensure = EnsureAlias::new(
        intent.clone(),
        AliasLeaseAcquisitionV1::new(1, None),
        guard.clone(),
    );
    let instruction: InstructionBox = ensure.into();
    let (wire_id, framed_payload) = iroha_data_model::isi::framed_instruction_payload(&instruction)
        .expect("registered ensure instruction");
    AliasTransactionPlanV1::new(AliasTransactionPlanBodyV1 {
        version: AliasTransactionPlanBodyV1::VERSION,
        authority: client.account.clone(),
        chain_id: client.chain.clone(),
        anchor: AliasPlanAnchorV1 {
            block_height: 1,
            block_hash: Hash::new(b"alias-client-plan-anchor"),
        },
        resources: vec![AliasPlanResourceV1 {
            intent: intent.clone(),
            disposition: AliasPlanDispositionV1::Create,
            quote: Some(AliasLeaseQuoteV1 {
                target: intent.target(),
                pricing_class: 0,
                exact_amount: 5_u64.into(),
                guard: guard.clone(),
                expires_at_ms: 10,
                grace_expires_at_ms: 20,
                redemption_expires_at_ms: 30,
            }),
            instruction_index: Some(0),
        }],
        instructions: vec![AliasFramedInstructionV1 {
            wire_id: wire_id.to_owned(),
            framed_payload,
        }],
        totals_by_asset: vec![AliasAssetTotalV1 {
            payment_asset: guard.expected_payment_asset,
            amount: 5_u64.into(),
        }],
        warnings: Vec::new(),
        blockers: Vec::new(),
        // The planner's own short lifetime may be stricter than the quote guard.
        valid_until_ms: u64::MAX - 2,
    })
}

fn account_onboarding_plan_fixture(
    client: &Client,
) -> (
    AccountOnboardingPlanRequestV1,
    AccountOnboardingPlanReceiptV1,
) {
    let request = AccountOnboardingPlanRequestV1::try_new(
        "merchant@banka.paynet",
        &client.account,
        ["CanSetKeyValueInAccount".to_owned()],
    )
    .expect("canonical onboarding request");
    let alias = ResolvedAccountAliasV1::new(
        request
            .alias
            .parse::<AccountAliasName>()
            .expect("alias literal"),
        DataSpaceId::new(7),
    );
    let intent = AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias,
        target_account: client.account.clone(),
        provision: AccountProvisionV1::Create,
        role: AccountAliasRoleV1::Primary,
    });
    let guard = AliasQuoteGuardV1 {
        expected_policy_version: 3,
        expected_payment_asset: AssetDefinitionId::new(
            DomainId::try_new("assets", "paynet").expect("asset domain"),
            "xor".parse().expect("asset name"),
        ),
        max_amount: 9_u64.into(),
        valid_until_ms: u64::MAX - 1,
    };
    let acquisition = AliasLeaseAcquisitionV1::new(1, None);
    let ensure: InstructionBox =
        EnsureAlias::new(intent.clone(), acquisition, guard.clone()).into();
    let (wire_id, framed_payload) = iroha_data_model::isi::framed_instruction_payload(&ensure)
        .expect("registered onboarding instruction");
    let signer = checked_random_keypair();
    let body = AccountOnboardingPlanBodyV1 {
        version: AccountOnboardingPlanBodyV1::VERSION,
        request: request.clone(),
        authority: AccountId::new(signer.public_key().clone()),
        chain_id: client.chain.clone(),
        anchor: AliasPlanAnchorV1 {
            block_height: 3,
            block_hash: Hash::new(b"account-onboarding-plan-anchor"),
        },
        resource: AliasPlanResourceV1 {
            intent: intent.clone(),
            disposition: AliasPlanDispositionV1::Create,
            quote: Some(AliasLeaseQuoteV1 {
                target: intent.target(),
                pricing_class: 0,
                exact_amount: 7_u64.into(),
                guard: guard.clone(),
                expires_at_ms: 10,
                grace_expires_at_ms: 20,
                redemption_expires_at_ms: 30,
            }),
            instruction_index: Some(0),
        },
        acquisition,
        quote_guard: guard,
        instructions: vec![AliasFramedInstructionV1 {
            wire_id: wire_id.to_owned(),
            framed_payload,
        }],
        owner_auto_renew_instruction: None,
        valid_until_ms: u64::MAX - 1,
    };
    let plan_hash = body.canonical_hash();
    let signature = Signature::try_new(signer.private_key(), plan_hash.as_ref())
        .expect("sign onboarding receipt");
    (
        request,
        AccountOnboardingPlanReceiptV1 {
            body,
            plan_hash,
            signature,
        },
    )
}

fn alias_renewal_request_fixture(client: &Client) -> AliasLeaseRenewPlanRequestV1 {
    let alias = ResolvedAccountAliasV1::new(
        "merchant@banka.paynet"
            .parse::<AccountAliasName>()
            .expect("alias literal"),
        DataSpaceId::new(7),
    );
    let payment_asset = AssetDefinitionId::new(
        DomainId::try_new("assets", "paynet").expect("asset domain"),
        "xor".parse().expect("asset name"),
    );
    let _ = client;
    AliasLeaseRenewPlanRequestV1::new(RenewAliasLease::new(
        AliasTargetV1::AccountAlias(alias),
        1_000,
        2_000,
        AliasQuoteGuardV1 {
            expected_policy_version: 1,
            expected_payment_asset: payment_asset,
            max_amount: 10_u64.into(),
            valid_until_ms: u64::MAX,
        },
    ))
}

fn alias_renewal_plan_fixture(client: &Client) -> AliasLifecycleTransactionPlanV1 {
    let request = alias_renewal_request_fixture(client);
    let instruction: InstructionBox = request.renewal.clone().into();
    let (wire_id, framed_payload) = iroha_data_model::isi::framed_instruction_payload(&instruction)
        .expect("registered renewal instruction");
    AliasLifecycleTransactionPlanV1::new(AliasLifecycleTransactionPlanBodyV1 {
        version: AliasLifecycleTransactionPlanBodyV1::VERSION,
        authority: client.account.clone(),
        chain_id: client.chain.clone(),
        anchor: AliasPlanAnchorV1 {
            block_height: 2,
            block_hash: Hash::new(b"alias-lifecycle-plan-anchor"),
        },
        operation: AliasLifecycleOperationV1::RenewLease(request.renewal.clone()),
        disposition: AliasLifecyclePlanDispositionV1::Apply,
        instruction: Some(AliasFramedInstructionV1 {
            wire_id: wire_id.to_owned(),
            framed_payload,
        }),
        quote: Some(AliasLeaseQuoteV1 {
            target: request.renewal.target.clone(),
            pricing_class: 0,
            exact_amount: 5_u64.into(),
            guard: request.renewal.quote_guard.clone(),
            expires_at_ms: request.renewal.target_expiry_ms,
            grace_expires_at_ms: 2_100,
            redemption_expires_at_ms: 2_200,
        }),
        totals_by_asset: vec![AliasAssetTotalV1 {
            payment_asset: request.renewal.quote_guard.expected_payment_asset,
            amount: 5_u64.into(),
        }],
        warnings: Vec::new(),
        blockers: Vec::new(),
        valid_until_ms: request.renewal.quote_guard.valid_until_ms,
    })
}

fn alias_auto_renew_noop_fixture(client: &Client) -> AliasLifecycleTransactionPlanV1 {
    let target = alias_renewal_request_fixture(client).renewal.target;
    let operation = ConfigureAliasAutoRenew::new(target, 7, None);
    AliasLifecycleTransactionPlanV1::new(AliasLifecycleTransactionPlanBodyV1 {
        version: AliasLifecycleTransactionPlanBodyV1::VERSION,
        authority: client.account.clone(),
        chain_id: client.chain.clone(),
        anchor: AliasPlanAnchorV1 {
            block_height: 2,
            block_hash: Hash::new(b"alias-auto-renew-noop-anchor"),
        },
        operation: AliasLifecycleOperationV1::ConfigureAutoRenew(operation),
        disposition: AliasLifecyclePlanDispositionV1::NoOp,
        instruction: None,
        quote: None,
        totals_by_asset: Vec::new(),
        warnings: Vec::new(),
        blockers: Vec::new(),
        valid_until_ms: u64::MAX,
    })
}

fn lifecycle_status_fixture(enabled: bool) -> LaneLifecycleStatusV1 {
    let catalog = LaneCatalog::default();
    let incarnations = std::collections::BTreeMap::from([(
        LaneId::SINGLE,
        Hash::new(b"client-http-lifecycle-incarnation"),
    )]);
    LaneLifecycleStatusV1::new(enabled, &catalog, &incarnations).expect("valid lifecycle status")
}

struct FailingClientRng;

#[derive(Debug)]
struct FailingClientRngError;

impl std::fmt::Display for FailingClientRngError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("failing client RNG")
    }
}

impl rand::rand_core::TryRngCore for FailingClientRng {
    type Error = FailingClientRngError;

    fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
        Err(FailingClientRngError)
    }

    fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
        Err(FailingClientRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
        Err(FailingClientRngError)
    }
}

impl rand::rand_core::TryCryptoRng for FailingClientRng {}

fn assert_canonical_account_signed_request(client: &Client, snapshot: &RequestSnapshot) {
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    for header in [
        HEADER_ACCOUNT,
        HEADER_SIGNATURE,
        HEADER_TIMESTAMP_MS,
        HEADER_NONCE,
    ] {
        assert_eq!(
            snapshot
                .headers
                .iter()
                .filter(|(name, _)| name == header)
                .count(),
            1,
            "canonical authentication header {header} must be sent exactly once",
        );
    }
    assert_eq!(
        headers.get(HEADER_ACCOUNT),
        Some(&client.account.to_string()),
        "request signer must be the configured client account",
    );
    let timestamp_ms = headers
        .get(HEADER_TIMESTAMP_MS)
        .expect("timestamp header")
        .parse::<u64>()
        .expect("timestamp header should parse");
    let nonce = headers.get(HEADER_NONCE).expect("nonce header");
    assert!(!nonce.is_empty(), "nonce must not be empty");
    let signature_bytes = base64::engine::general_purpose::STANDARD
        .decode(
            headers
                .get(HEADER_SIGNATURE)
                .expect("signature header")
                .as_bytes(),
        )
        .expect("signature header should decode");
    let signature = Signature::try_from_bytes(&signature_bytes)
        .expect("account signature header must pass checked admission");
    let signed_message = Client::operator_request_message(
        &snapshot.method,
        &snapshot.url,
        &snapshot.body,
        timestamp_ms,
        nonce,
    );
    signature
        .verify(client.key_pair.public_key(), &signed_message)
        .expect("signature must cover the exact method, path, query, and body");
}

fn assert_canonical_account_signed_json_request(client: &Client, snapshot: &RequestSnapshot) {
    assert_canonical_account_signed_request(client, snapshot);
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    assert_eq!(
        headers.get("content-type"),
        Some(&APPLICATION_JSON.to_owned()),
    );
}

fn decode_canonical_account_signed_json_body(
    client: &Client,
    snapshot: &RequestSnapshot,
) -> JsonValue {
    assert_canonical_account_signed_json_request(client, snapshot);
    assert_single_accept_header(snapshot, APPLICATION_JSON);
    norito::json::from_slice(&snapshot.body).expect("decode canonical signed JSON request body")
}

type SignedJsonPostCall<'a> = dyn FnMut(&Client) -> Result<HttpResponse<Vec<u8>>> + 'a;

fn capture_canonical_signed_json_post(
    response: HttpResponse<Vec<u8>>,
    expected_path: &str,
    context: &str,
    call: &mut SignedJsonPostCall<'_>,
) -> JsonValue {
    let client = client_with_base_url(base_url());
    let (_, snapshot) = capture_single_request(response, || {
        call(&client).expect(context);
    });
    assert_route(&snapshot, HttpMethod::POST, expected_path);
    decode_canonical_account_signed_json_body(&client, &snapshot)
}

fn assert_route(snapshot: &RequestSnapshot, method: HttpMethod, path: &str) {
    assert_eq!(snapshot.method, method);
    assert_eq!(snapshot.url.path(), path);
}

fn assert_route_with_query(
    snapshot: &RequestSnapshot,
    method: HttpMethod,
    path: &str,
    query: Option<&str>,
) {
    assert_route(snapshot, method, path);
    assert_eq!(snapshot.url.query(), query);
}

fn assert_response_bound(snapshot: &RequestSnapshot, expected: usize) {
    assert_eq!(snapshot.max_response_bytes, expected);
}

fn assert_json_str(value: &JsonValue, field: &str, expected: &str) {
    assert_eq!(value.get(field).and_then(JsonValue::as_str), Some(expected));
}

fn assert_json_u64(value: &JsonValue, field: &str, expected: u64) {
    assert_eq!(value.get(field).and_then(JsonValue::as_u64), Some(expected));
}

fn assert_json_bool(value: &JsonValue, field: &str, expected: bool) {
    assert_eq!(
        value.get(field).and_then(JsonValue::as_bool),
        Some(expected)
    );
}

fn assert_error_contains(error: &eyre::Report, expected: &str) {
    assert!(error.to_string().contains(expected), "{error}");
}

fn assert_endpoint_error_contains(path: &str, err: &eyre::Report, expected: &str) {
    assert!(
        err.to_string().contains(expected),
        "{path} returned unexpected error: {err}"
    );
}

fn ok_content_response(content_type: &str, body: Vec<u8>) -> HttpResponse<Vec<u8>> {
    HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", content_type)
        .body(body)
        .expect("JSON response build")
}

fn capture_single_request<T>(
    response: HttpResponse<Vec<u8>>,
    action: impl FnOnce() -> T,
) -> (T, RequestSnapshot) {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let output = with_mock_http(respond_with(&store, response), action);
    let mut snapshots = store.lock().expect("snapshot store");
    assert_eq!(snapshots.len(), 1, "expected exactly one HTTP request");
    (output, snapshots.pop().expect("captured request"))
}

type ByteResponseCall = fn(&Client) -> Result<HttpResponse<Vec<u8>>>;

fn run_json_http_route(
    call: ByteResponseCall,
    path: &str,
    query: Option<&str>,
    context: &str,
    account_signed: bool,
) {
    let client = client_with_base_url(base_url());
    let (_, snapshot) = capture_single_request(json_response(StatusCode::OK, "{}"), || {
        call(&client).expect(context);
    });
    assert_route_with_query(&snapshot, HttpMethod::GET, path, query);
    if account_signed {
        assert!(snapshot.body.is_empty());
        assert_canonical_account_signed_request(&client, &snapshot);
    }
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
}

fn assert_filter_query(
    path: &str,
    expected_query: &str,
    apply: impl FnOnce(
        crate::http_default::DefaultRequestBuilder,
    ) -> crate::http_default::DefaultRequestBuilder,
) {
    let client = Client::new(config_factory());
    let url = join_torii_url(&client.torii_url, path);
    let request = apply(client.default_request(HttpMethod::GET, url))
        .build()
        .expect("build filtered request");
    assert_eq!(request.uri().query(), Some(expected_query));
}

fn empty_signed_transaction(client: &Client) -> SignedTransaction {
    client.build_transaction(
        Vec::<InstructionBox>::new(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
    )
}

fn submit_transaction_rejected_by_capabilities(
    capabilities_body: &str,
) -> (eyre::Report, RequestSnapshot) {
    let client = client_with_base_url(base_url());
    let transaction = empty_signed_transaction(&client);
    let (error, snapshot) =
        capture_single_request(json_response(StatusCode::OK, capabilities_body), || {
            client
                .submit_transaction(&transaction)
                .expect_err("transaction submission should fail")
        });
    assert_eq!(snapshot.url.path(), "/v1/node/capabilities");
    (error, snapshot)
}

fn assert_transient_capabilities_probe_is_tolerated(
    status: StatusCode,
    body: &'static [u8],
    submission_context: &str,
) {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let is_capabilities = snapshot.url.path() == "/v1/node/capabilities";
            store.lock().expect("snapshot lock").push(snapshot);
            Ok(HttpResponse::builder()
                .status(if is_capabilities {
                    status
                } else {
                    StatusCode::OK
                })
                .body(if is_capabilities {
                    body.to_vec()
                } else {
                    Vec::new()
                })
                .expect("response build"))
        }
    };

    with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        client
            .submit_transaction(&empty_signed_transaction(&client))
            .expect(submission_context);
        assert!(matches!(
            *client
                .data_model_compatibility
                .lock()
                .expect("data model compatibility lock"),
            DataModelCompatibility::Unchecked
        ));
    });

    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2, "capability probe + transaction");
    assert_eq!(snapshots[0].url.path(), "/v1/node/capabilities");
    assert_eq!(snapshots[1].url.path(), torii_uri::TRANSACTION);
}

fn assert_unsigned_json_request(snapshot: &RequestSnapshot) {
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    for header in [
        HEADER_ACCOUNT,
        HEADER_SIGNATURE,
        HEADER_TIMESTAMP_MS,
        HEADER_NONCE,
    ] {
        assert!(
            !headers.contains_key(header),
            "unsigned request must not send canonical authentication header {header}",
        );
    }
    assert_eq!(
        headers.get("content-type"),
        Some(&APPLICATION_JSON.to_owned()),
    );
}

fn client_with_static_canonical_auth_headers() -> Client {
    let mut client = client_with_base_url(base_url());
    for header in [
        HEADER_ACCOUNT,
        HEADER_SIGNATURE,
        HEADER_TIMESTAMP_MS,
        HEADER_NONCE,
    ] {
        client
            .headers
            .insert(header.to_owned(), "untrusted-static-value".to_owned());
    }
    client
}

fn assert_account_alias_auth(client: &Client, snapshot: &RequestSnapshot, authenticated: bool) {
    if authenticated {
        assert_canonical_account_signed_json_request(client, snapshot);
    } else {
        assert_unsigned_json_request(snapshot);
    }
}

#[test]
fn signed_request_nonce_reports_rng_failure() {
    let mut rng = FailingClientRng;

    let error =
        Client::signed_request_nonce_with_rng(&mut rng).expect_err("RNG failure must report");

    let message = error.to_string();
    assert!(message.contains("signed request nonce OS RNG failed"));
    assert!(message.contains("failing client RNG"));
}

fn assert_account_alias_resolve_request(authenticated: bool, index: Option<u64>) {
    let client = client_with_static_canonical_auth_headers();
    let alias = "bright-brook-5859@ubl.sbp"
        .parse::<AccountAliasName>()
        .expect("canonical alias");
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasResolutionWireV1 {
            alias: alias.to_string(),
            account_id: TEST_WORKER_I105.to_owned(),
            index,
            source: Some("active_sns".to_owned()),
        })
        .expect("encode alias resolution"),
    );

    let (resolved, snapshot) = capture_single_request(response, || {
        if authenticated {
            client.resolve_account_alias_authenticated(&alias)
        } else {
            client.resolve_account_alias_unsigned(&alias)
        }
        .expect("alias resolve request")
        .expect("alias exists")
    });
    assert_eq!(resolved.alias(), &alias);
    assert_eq!(resolved.index(), index.map(AliasIndex));
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/resolve");
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode alias resolve body");
    assert_eq!(
        body,
        norito::json!({ "alias": "bright-brook-5859@ubl.sbp" }),
    );
    assert_account_alias_auth(&client, &snapshot, authenticated);
}

#[test]
fn account_alias_resolve_preserves_authentication_modes() {
    for (authenticated, index) in [(false, Some(7)), (true, None)] {
        eprintln!("case: authenticated={authenticated}, index={index:?}");
        assert_account_alias_resolve_request(authenticated, index);
    }
}

fn assert_account_alias_index_request(authenticated: bool) {
    let client = client_with_static_canonical_auth_headers();
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasIndexResolutionWireV1 {
            index: 42,
            alias: "bright-brook-5859@ubl.sbp".to_owned(),
            account_id: TEST_WORKER_I105.to_owned(),
            source: Some("active_sns".to_owned()),
        })
        .expect("encode alias-index resolution"),
    );

    let (_, snapshot) = capture_single_request(response, || {
        if authenticated {
            client.resolve_account_alias_index_authenticated(AliasIndex(42))
        } else {
            client.resolve_account_alias_index_unsigned(AliasIndex(42))
        }
        .expect("alias-index resolve request")
        .expect("index exists");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/resolve-index");
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode alias-index resolve body");
    assert_eq!(body, norito::json!({ "index": 42_u64 }));
    assert_account_alias_auth(&client, &snapshot, authenticated);
}

#[test]
fn account_alias_index_preserves_authentication_modes() {
    for authenticated in [false, true] {
        eprintln!("case: authenticated={authenticated}");
        assert_account_alias_index_request(authenticated);
    }
}

fn assert_account_alias_by_account_request(authenticated: bool) {
    let client = client_with_static_canonical_auth_headers();
    let account_id = parse_canonical_i105_account_id(TEST_WORKER_I105, "fixture account")
        .expect("canonical fixture account");
    let request = AccountAliasesByAccountRequestV1::try_new(&account_id, Some("sbp"), Some("ubl"))
        .expect("canonical by-account request");
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasesByAccountWireV1 {
            account_id: TEST_WORKER_I105.to_owned(),
            total: 1,
            items: vec![AccountAliasListItemWireV1 {
                alias: "bright-brook-5859@ubl.sbp".to_owned(),
                dataspace: "sbp".to_owned(),
                domain: Some("ubl".to_owned()),
                is_primary: true,
            }],
            source: Some("on_chain".to_owned()),
        })
        .expect("encode aliases-by-account response"),
    );

    let (_, snapshot) = capture_single_request(response, || {
        if authenticated {
            client.list_account_aliases_authenticated(&request)
        } else {
            client.list_account_aliases_unsigned(&request)
        }
        .expect("alias-by-account request")
        .expect("account aliases exist");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/by-account");
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode alias-by-account body");
    assert_eq!(
        body,
        norito::json!({
            "account_id": TEST_WORKER_I105,
            "dataspace": "sbp",
            "domain": "ubl",
        }),
    );
    assert_account_alias_auth(&client, &snapshot, authenticated);
}

#[test]
fn account_alias_by_account_preserves_authentication_modes() {
    for authenticated in [false, true] {
        eprintln!("case: authenticated={authenticated}");
        assert_account_alias_by_account_request(authenticated);
    }
}

#[test]
fn typed_account_alias_reads_map_not_found_to_none() {
    let alias = "merchant@banka.paynet"
        .parse::<AccountAliasName>()
        .expect("canonical alias");
    assert!(
        decode_account_alias_resolution(&empty_response(StatusCode::NOT_FOUND), &alias)
            .expect("404 is a typed miss")
            .is_none()
    );
    assert!(
        decode_account_alias_index_resolution(
            &empty_response(StatusCode::NOT_FOUND),
            AliasIndex(9),
        )
        .expect("404 is a typed index miss")
        .is_none()
    );
    let account = parse_canonical_i105_account_id(TEST_WORKER_I105, "fixture account")
        .expect("canonical fixture account");
    let request = AccountAliasesByAccountRequestV1::try_new(&account, None, None)
        .expect("unfiltered request");
    assert!(
        decode_account_aliases_by_account(&empty_response(StatusCode::NOT_FOUND), &request)
            .expect("404 is a typed list miss")
            .is_none()
    );
}

#[test]
fn typed_account_alias_models_normalize_requests_and_serialize_canonical_responses() {
    let account = parse_canonical_i105_account_id(TEST_WORKER_I105, "fixture account")
        .expect("canonical fixture account");
    let request =
        AccountAliasesByAccountRequestV1::try_new(&account, Some("PayNet"), Some("Banka"))
            .expect("scope labels normalize deterministically");
    assert_eq!(request.dataspace().map(AsRef::as_ref), Some("paynet"));
    assert_eq!(request.domain().map(AsRef::as_ref), Some("banka"));
    assert!(AccountAliasesByAccountRequestV1::try_new(&account, None, Some("banka")).is_err());

    let response = AccountAliasResolutionV1::try_new(
        "merchant@banka.paynet"
            .parse::<AccountAliasName>()
            .expect("canonical alias"),
        account,
        Some(AliasIndex(17)),
        Some("active_sns".to_owned()),
    )
    .expect("canonical response");
    let json: JsonValue = norito::json::from_str(
        &norito::json::to_json(&response).expect("serialize typed response"),
    )
    .expect("decode response JSON");
    assert_eq!(json["alias"].as_str(), Some("merchant@banka.paynet"));
    let expected_account = response.account_id().to_string();
    assert_eq!(json["account_id"].as_str(), Some(expected_account.as_str()));
    assert_eq!(json["index"].as_u64(), Some(17));
    assert_eq!(json["source"].as_str(), Some("active_sns"));
    assert!(
        AccountAliasResolutionV1::try_new(
            response.alias().clone(),
            response.account_id().clone(),
            None,
            Some("Active SNS".to_owned()),
        )
        .is_err()
    );
}

#[test]
fn typed_account_alias_reads_reject_substituted_response_selectors() {
    let alias = "merchant@banka.paynet"
        .parse::<AccountAliasName>()
        .expect("canonical alias");
    let substituted_alias = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasResolutionWireV1 {
            alias: "other@banka.paynet".to_owned(),
            account_id: TEST_WORKER_I105.to_owned(),
            index: None,
            source: Some("on_chain".to_owned()),
        })
        .expect("encode substituted alias response"),
    );
    let error = decode_account_alias_resolution(&substituted_alias, &alias)
        .expect_err("substituted alias selector must fail");
    assert_error_contains(&error, "selector");

    let substituted_index = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasIndexResolutionWireV1 {
            index: 10,
            alias: alias.to_string(),
            account_id: TEST_WORKER_I105.to_owned(),
            source: Some("on_chain".to_owned()),
        })
        .expect("encode substituted index response"),
    );
    let error = decode_account_alias_index_resolution(&substituted_index, AliasIndex(9))
        .expect_err("substituted index selector must fail");
    assert_error_contains(&error, "selector");

    let requested_account = parse_canonical_i105_account_id(TEST_WORKER_I105, "fixture account")
        .expect("canonical fixture account");
    let request = AccountAliasesByAccountRequestV1::try_new(
        &requested_account,
        Some("paynet"),
        Some("banka"),
    )
    .expect("filtered request");
    let substituted_account = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasesByAccountWireV1 {
            account_id: TEST_AUDITOR_I105.to_owned(),
            total: 0,
            items: Vec::new(),
            source: Some("on_chain".to_owned()),
        })
        .expect("encode substituted account response"),
    );
    let error = decode_account_aliases_by_account(&substituted_account, &request)
        .expect_err("substituted account selector must fail");
    assert_error_contains(&error, "selector");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test keeps the complete fail-closed canonicality and cross-field consistency payload matrix together"
)]
fn typed_account_alias_reads_reject_noncanonical_or_inconsistent_payloads() {
    let alias = "merchant@banka.paynet"
        .parse::<AccountAliasName>()
        .expect("canonical alias");
    let noncanonical_alias = json_response(
        StatusCode::OK,
        &format!(
            r#"{{"alias":"Merchant@Banka.Paynet","account_id":"{TEST_WORKER_I105}","source":"on_chain"}}"#
        ),
    );
    let error = decode_account_alias_resolution(&noncanonical_alias, &alias)
        .expect_err("non-canonical response alias must fail");
    assert_error_contains(&error, "canonical");

    let account = parse_canonical_i105_account_id(TEST_WORKER_I105, "fixture account")
        .expect("canonical fixture account");
    let request =
        AccountAliasesByAccountRequestV1::try_new(&account, Some("paynet"), Some("banka"))
            .expect("filtered request");
    let inconsistent_scope = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasesByAccountWireV1 {
            account_id: TEST_WORKER_I105.to_owned(),
            total: 1,
            items: vec![AccountAliasListItemWireV1 {
                alias: alias.to_string(),
                dataspace: "other".to_owned(),
                domain: Some("banka".to_owned()),
                is_primary: true,
            }],
            source: Some("on_chain".to_owned()),
        })
        .expect("encode inconsistent list response"),
    );
    let error = decode_account_aliases_by_account(&inconsistent_scope, &request)
        .expect_err("redundant scope substitution must fail");
    assert_error_contains(&error, "scope fields");

    let unsorted = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasesByAccountWireV1 {
            account_id: TEST_WORKER_I105.to_owned(),
            total: 2,
            items: vec![
                AccountAliasListItemWireV1 {
                    alias: "zulu@banka.paynet".to_owned(),
                    dataspace: "paynet".to_owned(),
                    domain: Some("banka".to_owned()),
                    is_primary: false,
                },
                AccountAliasListItemWireV1 {
                    alias: "alpha@banka.paynet".to_owned(),
                    dataspace: "paynet".to_owned(),
                    domain: Some("banka".to_owned()),
                    is_primary: true,
                },
            ],
            source: Some("on_chain".to_owned()),
        })
        .expect("encode unsorted list response"),
    );
    let error = decode_account_aliases_by_account(&unsorted, &request)
        .expect_err("non-deterministic response ordering must fail");
    assert_error_contains(&error, "strict canonical alias order");

    let wrong_total = json_response(
        StatusCode::OK,
        &norito::json::to_json(&AccountAliasesByAccountWireV1 {
            account_id: TEST_WORKER_I105.to_owned(),
            total: 2,
            items: vec![AccountAliasListItemWireV1 {
                alias: alias.to_string(),
                dataspace: "paynet".to_owned(),
                domain: Some("banka".to_owned()),
                is_primary: true,
            }],
            source: Some("on_chain".to_owned()),
        })
        .expect("encode wrong-total list response"),
    );
    let error = decode_account_aliases_by_account(&wrong_total, &request)
        .expect_err("response total must equal the filtered item count");
    assert_error_contains(&error, "total");

    let unknown_field = json_response(
        StatusCode::OK,
        &format!(
            r#"{{"alias":"{alias}","account_id":"{TEST_WORKER_I105}","source":"on_chain","legacy":true}}"#
        ),
    );
    let error = decode_account_alias_resolution(&unknown_field, &alias)
        .expect_err("unknown response fields must fail");
    assert_error_contains(&error, "decode account-alias");
}

#[test]
fn alias_setup_plan_sends_canonical_account_signed_request() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let request = AliasSetupPlanRequestV1::new(Vec::new());
    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_alias_setup_plan(&request)
            .expect("signed alias setup planning request");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/setup/plan");
    let decoded: AliasSetupPlanRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("decode alias setup request");
    assert_eq!(decoded, request);
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn alias_setup_plan_response_is_bound_to_complete_signed_request() {
    let client = client_with_base_url(base_url());
    let plan = alias_setup_plan_fixture(&client);
    let instruction = iroha_data_model::isi::decode_instruction_from_pair(
        &plan.body.instructions[0].wire_id,
        &plan.body.instructions[0].framed_payload,
    )
    .expect("decode fixture frame");
    let request = AliasSetupPlanRequestV1::new(vec![
        instruction
            .as_any()
            .downcast_ref::<EnsureAlias>()
            .expect("ensure fixture")
            .clone(),
    ]);
    let response_body = norito::json::to_json(&plan).expect("encode plan response");
    let response = json_response(StatusCode::OK, &response_body);

    let (actual, _) = capture_single_request(response, || {
        client
            .plan_alias_setup(&request)
            .expect("verified typed alias setup plan")
    });

    assert_eq!(actual, plan);
}

#[test]
fn alias_setup_plan_verification_preserves_exact_registry_frames() {
    let client = client_with_base_url(base_url());
    let plan = alias_setup_plan_fixture(&client);

    let instructions = client
        .verify_alias_setup_plan(&plan)
        .expect("valid alias setup plan");
    assert_eq!(instructions.len(), 1);
    assert!(
        instructions[0]
            .as_any()
            .downcast_ref::<EnsureAlias>()
            .is_some()
    );
    let ensure = instructions[0]
        .as_any()
        .downcast_ref::<EnsureAlias>()
        .expect("ensure instruction")
        .clone();
    let request = AliasSetupPlanRequestV1::new(vec![ensure]);
    client
        .verify_alias_setup_plan_for_request(&request, &plan)
        .expect("plan exactly matches signed request");
    let mut changed_request = request;
    changed_request.intents[0].acquisition.term_years = 2;
    let error = client
        .verify_alias_setup_plan_for_request(&changed_request, &plan)
        .expect_err("changed acquisition terms must fail");
    assert_error_contains(&error, "signed planning request");

    let payload = client
        .try_build_transaction_payload_from_items(
            instructions,
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        )
        .expect("build one normal alias setup transaction payload");
    let Executable::Instructions(payload_instructions) = payload.instructions else {
        panic!("alias setup apply must use an ordinary instruction transaction");
    };
    assert_eq!(payload_instructions.len(), 1);
    assert_eq!(payload.authority, client.account);
    assert_eq!(payload.chain, client.chain);

    let mut no_op_body = plan.body.clone();
    no_op_body.resources[0].disposition = AliasPlanDispositionV1::NoOp;
    no_op_body.resources[0].quote = None;
    no_op_body.totals_by_asset.clear();
    no_op_body.valid_until_ms = u64::MAX - 3;
    let no_op_plan = AliasTransactionPlanV1::new(no_op_body);
    client
        .verify_alias_setup_plan(&no_op_plan)
        .expect("finite planner deadline is valid without an acquisition quote");

    let mut hash_tampered = plan.clone();
    hash_tampered.body.valid_until_ms -= 1;
    let error = client
        .verify_alias_setup_plan(&hash_tampered)
        .expect_err("tampered plan hash must fail");
    assert_error_contains(&error, "plan hash");

    let mut frame_tampered_body = plan.body;
    frame_tampered_body.instructions[0].framed_payload.push(0);
    let frame_tampered = AliasTransactionPlanV1::new(frame_tampered_body);
    let error = client
        .verify_alias_setup_plan(&frame_tampered)
        .expect_err("non-canonical frame must fail");
    assert!(
        error.to_string().contains("frame")
            || error.to_string().contains("decode alias setup instruction")
    );
}

#[test]
fn alias_lifecycle_planners_send_canonical_account_signed_requests() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let renewal = alias_renewal_request_fixture(&client);
    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_alias_lease_renew_plan(&renewal)
            .expect("signed alias renewal planning request");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/lease/renew/plan");
    let decoded: AliasLeaseRenewPlanRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("decode renewal request");
    assert_eq!(decoded, renewal);
    assert_canonical_account_signed_json_request(&client, &snapshot);

    let auto_request = AliasAutoRenewPlanRequestV1::new(ConfigureAliasAutoRenew::new(
        renewal.renewal.target,
        0,
        None,
    ));
    let response = json_response(StatusCode::OK, "{}");
    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_alias_auto_renew_plan(&auto_request)
            .expect("signed alias auto-renew planning request");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/aliases/auto-renew/plan");
    let decoded: AliasAutoRenewPlanRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("decode auto-renew request");
    assert_eq!(decoded, auto_request);
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn alias_lifecycle_plan_verification_binds_exact_operation_quote_and_frame() {
    let client = client_with_base_url(base_url());
    let request = alias_renewal_request_fixture(&client);
    let plan = alias_renewal_plan_fixture(&client);
    let instruction = client
        .verify_alias_renewal_plan_for_request(&request, &plan)
        .expect("verify exact renewal plan");
    assert!(
        instruction
            .as_any()
            .downcast_ref::<RenewAliasLease>()
            .is_some()
    );

    let mut quote_tampered_body = plan.body.clone();
    quote_tampered_body
        .quote
        .as_mut()
        .expect("renewal quote")
        .exact_amount = 6_u64.into();
    let quote_tampered = AliasLifecycleTransactionPlanV1::new(quote_tampered_body);
    let error = client
        .verify_alias_lifecycle_plan(&quote_tampered)
        .expect_err("quote/total mismatch must fail");
    assert_error_contains(&error, "total");

    let mut frame_tampered_body = plan.body;
    frame_tampered_body
        .instruction
        .as_mut()
        .expect("renewal frame")
        .framed_payload
        .push(0);
    let frame_tampered = AliasLifecycleTransactionPlanV1::new(frame_tampered_body);
    let error = client
        .verify_alias_lifecycle_plan(&frame_tampered)
        .expect_err("non-canonical lifecycle frame must fail");
    assert!(
        error.to_string().contains("frame")
            || error
                .to_string()
                .contains("decode alias lifecycle instruction")
    );

    let no_op = alias_auto_renew_noop_fixture(&client);
    assert!(
        client
            .verify_alias_lifecycle_plan(&no_op)
            .expect("verify exact auto-renew no-op")
            .is_none()
    );
    let mut invalid_noop_body = no_op.body;
    invalid_noop_body.instruction = Some(AliasFramedInstructionV1 {
        wire_id: ConfigureAliasAutoRenew::WIRE_ID.to_owned(),
        framed_payload: Vec::new(),
    });
    let invalid_noop = AliasLifecycleTransactionPlanV1::new(invalid_noop_body);
    assert!(client.verify_alias_lifecycle_plan(&invalid_noop).is_err());
}

#[test]
fn onboarding_readiness_uses_dedicated_header_and_decodes_shared_report() {
    let client = client_with_base_url(base_url());
    let token = "T".repeat(32);
    let report = iroha_data_model::alias_setup::AliasSetupReportV1::new(
        iroha_data_model::alias_setup::AliasSetupStatusV1::Ready,
        Vec::new(),
    );
    let response_body = norito::json::to_json(&report).expect("encode readiness report");
    let response = json_response(StatusCode::OK, &response_body);

    let (actual, snapshot) = capture_single_request(response, || {
        client
            .get_account_onboarding_readiness(&token)
            .expect("fetch onboarding readiness")
    });
    assert_eq!(actual, report);
    assert_route(
        &snapshot,
        HttpMethod::GET,
        "/v1/accounts/onboarding/readiness",
    );
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    assert_eq!(headers.get("x-iroha-onboarding-token"), Some(&token));
    assert!(snapshot.body.is_empty());
}

#[test]
fn sponsored_onboarding_plan_is_token_header_only_and_verified() {
    let client = client_with_base_url(base_url());
    let (request, receipt) = account_onboarding_plan_fixture(&client);
    let token = "P".repeat(32);
    let response_body = norito::json::to_json(&receipt).expect("encode onboarding receipt");
    let response = json_response(StatusCode::OK, &response_body);

    let (actual, snapshot) = capture_single_request(response, || {
        client
            .plan_account_onboarding(&request, &token)
            .expect("plan sponsored onboarding")
    });
    assert_eq!(actual, receipt);
    assert_route(&snapshot, HttpMethod::POST, "/v1/accounts/onboard/plan");
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    assert_eq!(headers.get("x-iroha-onboarding-token"), Some(&token));
    assert!(!String::from_utf8_lossy(&snapshot.body).contains(&token));
    let decoded: AccountOnboardingPlanRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("typed planning request");
    assert_eq!(decoded, request);
}

#[test]
fn sponsored_onboarding_apply_forwards_exact_receipt_without_secret_body_fields() {
    let client = client_with_base_url(base_url());
    let (_, receipt) = account_onboarding_plan_fixture(&client);
    let token = "A".repeat(32);
    let expected = AccountOnboardingResponseV1 {
        account_id: receipt.body.request.account_id.clone(),
        alias: receipt.body.request.alias.clone(),
        tx_hash_hex: Some("ab".repeat(32)),
        status: AccountOnboardingStatusV1::Queued,
        disposition: AliasPlanDispositionV1::Create,
    };
    let response_body = norito::json::to_json(&AccountOnboardingResponseWireV1 {
        account_id: expected.account_id.clone(),
        alias: expected.alias.clone(),
        tx_hash_hex: expected.tx_hash_hex.clone(),
        status: "Queued".to_owned(),
        disposition: expected.disposition,
    })
    .expect("encode onboarding result");
    let response = json_response(StatusCode::ACCEPTED, &response_body);

    let (actual, snapshot) = capture_single_request(response, || {
        client
            .apply_account_onboarding(&receipt, &token)
            .expect("apply sponsored onboarding receipt")
    });
    assert_eq!(actual, expected);
    assert_route(&snapshot, HttpMethod::POST, "/v1/accounts/onboard");
    let headers: HashMap<_, _> = snapshot.headers.iter().cloned().collect();
    assert_eq!(headers.get("x-iroha-onboarding-token"), Some(&token));
    assert!(!String::from_utf8_lossy(&snapshot.body).contains(&token));
    let decoded: AccountOnboardingApplyRequestV1 =
        norito::json::from_slice(&snapshot.body).expect("typed apply request");
    assert_eq!(decoded.receipt, receipt);
}

#[test]
fn sponsored_onboarding_disposition_transitions_are_monotonic() {
    use AliasPlanDispositionV1::{Conflict, Create, NoOp, Repair};

    for live in [Create, Repair, NoOp] {
        assert!(onboarding_disposition_transition_allowed(Create, live));
    }
    assert!(onboarding_disposition_transition_allowed(Repair, Repair));
    assert!(onboarding_disposition_transition_allowed(Repair, NoOp));
    assert!(onboarding_disposition_transition_allowed(NoOp, NoOp));

    for (planned, live) in [
        (NoOp, Repair),
        (NoOp, Create),
        (Repair, Create),
        (Conflict, NoOp),
        (Create, Conflict),
    ] {
        assert!(!onboarding_disposition_transition_allowed(planned, live));
    }
}

#[test]
fn sponsored_onboarding_apply_rejects_inconsistent_status_hash_or_disposition() {
    let client = client_with_base_url(base_url());
    let (_, receipt) = account_onboarding_plan_fixture(&client);
    let token = "R".repeat(32);
    let apply = |http_status, status: &str, disposition, tx_hash_hex: Option<String>| {
        let body = norito::json::to_json(&AccountOnboardingResponseWireV1 {
            account_id: receipt.body.request.account_id.clone(),
            alias: receipt.body.request.alias.clone(),
            tx_hash_hex,
            status: status.to_owned(),
            disposition,
        })
        .expect("encode onboarding response");
        let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        with_mock_http(
            respond_with(&store, json_response(http_status, &body)),
            || client.apply_account_onboarding(&receipt, &token),
        )
    };

    let ancillary_repair = apply(
        StatusCode::ACCEPTED,
        "Repaired",
        AliasPlanDispositionV1::NoOp,
        Some("cd".repeat(32)),
    )
    .expect("create plan may become an ancillary-only repair");
    assert_eq!(ancillary_repair.status, AccountOnboardingStatusV1::Repaired);

    let error = apply(
        StatusCode::ACCEPTED,
        "Queued",
        AliasPlanDispositionV1::Repair,
        Some("ab".repeat(32)),
    )
    .expect_err("Queued must report create");
    assert_error_contains(&error, "queued account onboarding");

    let error = apply(
        StatusCode::ACCEPTED,
        "Repaired",
        AliasPlanDispositionV1::Conflict,
        Some("ab".repeat(32)),
    )
    .expect_err("conflict must never be accepted");
    assert_error_contains(&error, "allowed transition");

    let error = apply(
        StatusCode::ACCEPTED,
        "Queued",
        AliasPlanDispositionV1::Create,
        Some("AB".repeat(32)),
    )
    .expect_err("non-canonical transaction hashes must fail");
    assert_error_contains(&error, "tx_hash_hex");

    let error = apply(
        StatusCode::OK,
        "Unchanged",
        AliasPlanDispositionV1::NoOp,
        Some("ab".repeat(32)),
    )
    .expect_err("unchanged responses must omit a transaction hash");
    assert_error_contains(&error, "unchanged account onboarding");
}

#[test]
fn sponsored_onboarding_rejects_short_tokens_and_tampered_receipts_before_http() {
    let client = client_with_base_url(base_url());
    let (request, mut receipt) = account_onboarding_plan_fixture(&client);
    let error = client
        .post_account_onboarding_plan(&request, "short")
        .expect_err("short token rejected");
    assert_error_contains(&error, "32 through 256");
    receipt.body.request.alias = "substituted@paynet".to_owned();
    let error = client
        .post_account_onboarding_apply(&receipt, &"T".repeat(32))
        .expect_err("tampered receipt rejected");
    assert_error_contains(&error, "hash or authority signature");
}

#[test]
fn sponsored_onboarding_rejects_unbounded_or_misdirected_owner_follow_up() {
    fn resign(receipt: &mut AccountOnboardingPlanReceiptV1) {
        let signer = checked_random_keypair();
        receipt.body.authority = AccountId::new(signer.public_key().clone());
        receipt.plan_hash = receipt.body.canonical_hash();
        receipt.signature = Signature::try_new(signer.private_key(), receipt.plan_hash.as_ref())
            .expect("re-sign onboarding receipt fixture");
    }

    let client = client_with_base_url(base_url());
    let (request, mut receipt) = account_onboarding_plan_fixture(&client);
    let other_alias = ResolvedAccountAliasV1::new(
        "other@banka.paynet"
            .parse::<AccountAliasName>()
            .expect("other alias literal"),
        DataSpaceId::new(7),
    );
    let follow_up: InstructionBox =
        ConfigureAliasAutoRenew::new(AliasTargetV1::AccountAlias(other_alias), 0, None).into();
    let (wire_id, framed_payload) = iroha_data_model::isi::framed_instruction_payload(&follow_up)
        .expect("registered owner auto-renew instruction");
    receipt.body.owner_auto_renew_instruction = Some(AliasFramedInstructionV1 {
        wire_id: wire_id.to_owned(),
        framed_payload,
    });
    resign(&mut receipt);
    let error = decode_and_verify_account_onboarding_plan_for_request(&request, &receipt)
        .expect_err("mismatched owner follow-up target must fail");
    assert_error_contains(&error, "targets a different alias");

    let (request, mut receipt) = account_onboarding_plan_fixture(&client);
    receipt.body.valid_until_ms = u64::MAX;
    receipt.body.quote_guard.valid_until_ms = u64::MAX;
    resign(&mut receipt);
    let error = decode_and_verify_account_onboarding_plan_for_request(&request, &receipt)
        .expect_err("unbounded receipt deadline must fail");
    assert_error_contains(&error, "finite, nonzero deadline");
}

fn assert_account_permissions_request(page: Option<(u64, u64)>) {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, r#"{"items":[]}"#);
    let (_, snapshot) = capture_single_request(response, || {
        if let Some((limit, offset)) = page {
            client
                .get_account_permissions_page_response(&client.account, limit, offset)
                .expect("signed exact account-permissions page read");
        } else {
            client
                .get_account_permissions_response(&client.account)
                .expect("signed exact account-permissions read");
        }
    });
    let account_id = client.account.to_string();
    let expected_url = join_torii_url_with_path_segments(
        &base_url(),
        "v1/accounts",
        &[account_id.as_str(), "permissions"],
    );
    assert_route(&snapshot, HttpMethod::GET, expected_url.path());
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect::<HashMap<_, _>>(),
        HashMap::from([
            (
                "limit".to_owned(),
                page.map_or(500, |(limit, _)| limit).to_string(),
            ),
            (
                "offset".to_owned(),
                page.map_or(0, |(_, offset)| offset).to_string(),
            ),
            ("count_mode".to_owned(), "exact".to_owned()),
        ])
    );
    assert!(snapshot.body.is_empty());
    assert_canonical_account_signed_request(&client, &snapshot);
}

#[test]
fn account_permissions_reads_are_exact_and_canonically_signed() {
    for page in [None, Some((17, 34))] {
        eprintln!("case: page={page:?}");
        assert_account_permissions_request(page);
    }
}

#[test]
fn fee_sponsor_program_by_id_is_exact_and_canonically_signed() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let program_id = FeeSponsorProgramId::new(
        client.account.clone(),
        "retail".parse().expect("canonical program name"),
    );

    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_fee_sponsor_program_by_id(&program_id)
            .expect("signed exact fee-sponsor-program read");
    });
    assert_route(
        &snapshot,
        HttpMethod::POST,
        "/v1/fee-sponsor-programs/by-id",
    );
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode program selector body");
    assert_eq!(
        body,
        norito::json!({
            "program_id": (program_id.to_string()),
        })
    );
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn fee_quote_preserves_the_exact_unsigned_payload_and_is_canonically_signed() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let payload = client
        .try_build_transaction_payload(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        )
        .expect("build exact unsigned fee quote payload");
    let signed = client
        .try_sign_transaction_payload(payload.clone())
        .expect("sign exact quoted payload");
    assert_eq!(signed.payload(), &payload);

    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_fee_quote_response(&payload)
            .expect("signed exact fee quote request");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/fees/quote");
    let decoded: FeeQuoteRequest =
        norito::json::from_slice(&snapshot.body).expect("decode fee quote body");
    assert_eq!(decoded.payload, payload);
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn quote_to_sign_rejects_authority_substitution() {
    let client = client_with_base_url(base_url());
    let mut payload = client
        .try_build_transaction_payload(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        )
        .expect("build unsigned quote payload");
    payload.authority = AccountId::new(checked_random_keypair().public_key().clone());

    let error = client
        .try_sign_transaction_payload(payload)
        .expect_err("client must not normalize a quoted authority substitution");
    assert!(
        error
            .to_string()
            .contains("does not match the client signing key")
    );
}

#[test]
fn applying_fee_quote_preserves_selected_payer_and_gas_bound() {
    let client = client_with_base_url(base_url());
    let mut payload = client
        .try_build_transaction_payload(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10)),
            Metadata::default(),
        )
        .expect("build unsigned quote payload");
    let original = payload.clone();
    let error = apply_fee_quote_intent(
        &mut payload,
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(11)),
    )
    .expect_err("quote must not change the signed gas bound");
    assert_error_contains(&error, "gas bound");
    assert_eq!(payload, original, "rejected quote must not mutate payload");

    apply_fee_quote_intent(
        &mut payload,
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10)),
    )
    .expect("same payer and gas bound may update charge maxima");
}

#[test]
fn contract_alias_resolve_sends_canonical_account_signed_request() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let alias: iroha_data_model::smart_contract::ContractAlias =
        "router::universal".parse().expect("contract alias");

    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_contract_alias_resolve(&alias)
            .expect("signed contract alias resolve request");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/contracts/aliases/resolve");
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode contract alias body");
    assert_eq!(body, norito::json!({ "contract_alias": alias }));
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn contract_deployment_state_sends_one_canonical_account_signed_request() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let alias: iroha_data_model::smart_contract::ContractAlias =
        "router::universal".parse().expect("contract alias");

    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_contract_deployment_state(&alias)
            .expect("signed contract deployment-state request");
    });
    assert_route(
        &snapshot,
        HttpMethod::POST,
        "/v1/contracts/deployment-state",
    );
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode deployment-state body");
    assert_eq!(
        body,
        norito::json!({
            "authority": (client.account.to_string()),
            "contract_alias": alias,
        })
    );
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn governed_contract_read_sends_canonical_account_signed_request() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, "{}");
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &client.account,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");

    let (_, snapshot) = capture_single_request(response, || {
        client
            .get_gov_contract_json(&contract_address)
            .expect("signed governed contract read");
    });
    assert_route(
        &snapshot,
        HttpMethod::GET,
        &format!("/v1/gov/contracts/{contract_address}"),
    );
    assert!(snapshot.body.is_empty());
    assert_canonical_account_signed_request(&client, &snapshot);
}

#[test]
fn governed_contract_raw_read_preserves_bytes_for_strict_decoders() {
    let client = client_with_base_url(base_url());
    let raw = br#"{"found":false,"found":true}"#;
    let response = json_response(
        StatusCode::OK,
        std::str::from_utf8(raw).expect("fixture JSON"),
    );
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &client.account,
        1,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");

    let (response, snapshot) = capture_single_request(response, || {
        client
            .get_gov_contract_response(&contract_address)
            .expect("signed raw governed contract read")
    });

    assert_eq!(response.body(), raw);
    assert_canonical_account_signed_request(&client, &snapshot);
}

#[test]
fn contract_code_artifact_read_is_signed_canonical_bounded_and_hash_bound() {
    let client = client_with_base_url(base_url());
    let code = b"first-release-contract-artifact";
    let code_hash = hex::encode(iroha_crypto::Hash::new(code).as_ref());
    let code_b64 = base64::engine::general_purpose::STANDARD.encode(code);
    let response = json_response(StatusCode::OK, &format!(r#"{{"code_b64":"{code_b64}"}}"#));

    let (decoded, snapshot) = capture_single_request(response, || {
        client
            .get_contract_code_bytes(&code_hash)
            .expect("signed exact contract artifact read")
    });

    assert_eq!(decoded, code);
    assert_route(
        &snapshot,
        HttpMethod::GET,
        &format!("/v1/contracts/code-bytes/{code_hash}"),
    );
    assert!(snapshot.body.is_empty());
    assert_response_bound(&snapshot, CONTRACT_CODE_ARTIFACT_RESPONSE_MAX_BYTES);
    assert_canonical_account_signed_request(&client, &snapshot);
}

#[test]
fn contract_code_artifact_read_rejects_nonexact_inputs_and_hostile_responses() {
    let client = client_with_base_url(base_url());
    let code = b"hash-bound-contract-artifact";
    let code_hash = hex::encode(iroha_crypto::Hash::new(code).as_ref());
    let code_b64 = base64::engine::general_purpose::STANDARD.encode(code);

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, "{}")),
        || {
            for invalid in [
                format!("A{}", &code_hash[1..]),
                format!(" {code_hash}"),
                code_hash[..63].to_owned(),
            ] {
                let _ = client
                    .get_contract_code_bytes(&invalid)
                    .expect_err("non-exact code hash must fail before I/O");
            }
        },
    );
    assert!(
        store.lock().expect("snapshot store").is_empty(),
        "invalid hashes must not issue HTTP requests"
    );

    for hostile in [
        "{}".to_owned(),
        r#"{"code_b64":"AA"}"#.to_owned(),
        format!(r#"{{"code_b64":"{code_b64}","unexpected":true}}"#),
        format!(r#"{{"code_b64":"{code_b64}","code_b64":"{code_b64}"}}"#),
        format!(
            r#"{{"code_b64":"{}"}}"#,
            base64::engine::general_purpose::STANDARD.encode(b"different artifact")
        ),
    ] {
        let response = json_response(StatusCode::OK, &hostile);
        with_mock_http(
            move |_| Ok(response.clone()),
            || {
                let _ = client
                    .get_contract_code_bytes(&code_hash)
                    .expect_err("hostile artifact response must fail closed");
            },
        );
    }
}

#[test]
fn multisig_reads_are_account_signed_for_concrete_selectors() {
    let client = client_with_base_url(base_url());
    let account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let response = json_response(
        StatusCode::OK,
        &format!(
            r#"{{"resolved_multisig_account_id":"{account_id}","proposals":[],"next_cursor":null}}"#
        ),
    );
    let request = MultisigProposalsQueryRequest {
        multisig_account_id: Some(account_id.clone()),
        multisig_account_alias: None,
        status: Vec::new(),
        cursor: None,
        limit: Some(10),
    };

    let (_, snapshot) = capture_single_request(response, || {
        client
            .post_multisig_proposals_query(&request)
            .expect("signed multisig read");
    });
    assert_route(&snapshot, HttpMethod::POST, "/v1/multisig/proposals/query");
    assert_canonical_account_signed_json_request(&client, &snapshot);
}

#[test]
fn multisig_reads_reject_response_selector_confusion_and_extensions() {
    let client = client_with_base_url(base_url());
    let requested = AccountId::new(checked_random_keypair().public_key().clone());
    let substituted = AccountId::new(checked_random_keypair().public_key().clone());
    let request = MultisigProposalsQueryRequest {
        multisig_account_id: Some(requested.clone()),
        multisig_account_alias: None,
        status: Vec::new(),
        cursor: None,
        limit: None,
    };

    for hostile in [
        format!(
            r#"{{"resolved_multisig_account_id":"{substituted}","proposals":[],"next_cursor":null}}"#
        ),
        format!(
            r#"{{"resolved_multisig_account_id":"{requested}","proposals":[],"next_cursor":null,"unexpected":true}}"#
        ),
    ] {
        let response = json_response(StatusCode::OK, &hostile);
        with_mock_http(
            move |_| Ok(response.clone()),
            || {
                let _ = client
                    .post_multisig_proposals_query(&request)
                    .expect_err("confused or extended multisig response must fail closed");
            },
        );
    }
}

#[test]
fn transaction_nonce_reports_rng_failure() {
    let mut rng = FailingClientRng;

    let error = Client::transaction_nonce_with_rng(&mut rng).expect_err("RNG failure must report");

    let message = error.to_string();
    assert!(message.contains("transaction nonce OS RNG failed"));
    assert!(message.contains("failing client RNG"));
}

#[derive(Clone, Copy)]
enum TransactionRngBuilder {
    Instructions,
    Items,
}

fn assert_transaction_builder_rng_failure(builder: TransactionRngBuilder) {
    let client = Client::new(Config {
        transaction_add_nonce: true,
        ..config_factory()
    });
    let mut rng = FailingClientRng;
    let result = match builder {
        TransactionRngBuilder::Instructions => client.try_build_transaction_with_rng(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
            &mut rng,
        ),
        TransactionRngBuilder::Items => client.try_build_transaction_from_items_with_rng(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
            &mut rng,
        ),
    };
    let error = match result {
        Ok(transaction) => match builder {
            TransactionRngBuilder::Instructions => panic!(
                "transaction nonce RNG unexpectedly succeeded with hash `{}`",
                transaction.hash()
            ),
            TransactionRngBuilder::Items => panic!(
                "transaction item nonce RNG unexpectedly succeeded with hash `{}`",
                transaction.hash()
            ),
        },
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("transaction nonce OS RNG failed"));
    assert!(message.contains("failing client RNG"));
}

#[test]
fn try_build_transaction_reports_nonce_rng_failure_when_enabled() {
    assert_transaction_builder_rng_failure(TransactionRngBuilder::Instructions);
}

#[test]
fn try_build_transaction_from_items_reports_nonce_rng_failure_when_enabled() {
    assert_transaction_builder_rng_failure(TransactionRngBuilder::Items);
}

#[test]
fn try_build_transaction_skips_rng_when_nonce_disabled() {
    let client = Client::new(Config {
        transaction_add_nonce: false,
        ..config_factory()
    });
    let mut rng = FailingClientRng;

    let transaction = client
        .try_build_transaction_with_rng(
            Vec::<InstructionBox>::new(),
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
            &mut rng,
        )
        .expect("transaction builder should not read RNG when nonce is disabled");

    assert_eq!(transaction.nonce(), None);
}
