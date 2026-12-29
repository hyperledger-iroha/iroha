use std::{
    num::NonZeroU64,
    str::FromStr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::{self, Bytes},
    extract::{DefaultBodyLimit, Path as AxumPath},
    http::Request,
    response::IntoResponse,
    routing::{get, post},
};
use base64::Engine as _;
use blake3;
use ed25519_dalek::{Signer, SigningKey};
use http_body_util::BodyExt;
use iroha_config::parameters::actual::SorafsTokenConfig;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, World},
};
use iroha_crypto::{
    Algorithm, Hash, HashOf, KeyPair, PublicKey, Signature as IrohaSignature, SignatureOf,
};
use iroha_data_model::{
    Encode, IntoKeyValue, Registrable,
    account::{Account, AccountId},
    asset::{Asset, AssetDefinition, AssetId},
    block::BlockHeader,
    domain::Domain,
    domain::DomainId,
    isi::sorafs::{
        SetSorafsProofOutcomeSignerPolicy, SorafsPdpProofOutcomeSubmissionV1,
        SorafsPotrProofOutcomeSubmissionV1, SorafsProofOutcomeSubmissionV1,
        SubmitSorafsProofOutcome,
    },
    metadata::Metadata,
    permission::{Permission, Permissions},
    soracloud::{
        SORA_DEPLOYMENT_BUNDLE_VERSION_V1, SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
        SoraContainerManifestV1, SoraDeploymentBundleV1, SoraServiceConfigEntryV1,
        SoraServiceDeploymentStateV1, SoraServiceManifestV1,
    },
    sorafs::{
        capacity::CapacityDeclarationRecord,
        moderation::{
            ADVERSARIAL_CORPUS_VERSION_V1, AdversarialCorpusManifestV1,
            AdversarialPerceptualFamilyV1, AdversarialPerceptualVariantV1,
            MODERATION_REPRO_MANIFEST_VERSION_V1, MODERATION_SIGNED_RESULT_VERSION_V1,
            MODERATION_TRUST_POLICY_VERSION_V1, ModerationModelFingerprintV1,
            ModerationModelScoreV1, ModerationReproBodyV1, ModerationReproManifestV1,
            ModerationReproSignatureV1, ModerationSeedMaterialV1, ModerationSignedScreeningBodyV1,
            ModerationSignedScreeningResultV1, ModerationThresholdsV1, ModerationTrustPolicyBodyV1,
            ModerationTrustPolicySignatureV1, ModerationTrustPolicyV1, ModerationTrustedSignerV1,
        },
        pin_registry::{
            ChunkerProfileHandle, ManifestAliasBinding, ManifestAliasRecord, ManifestDigest,
            PinFeePayment, PinManifestRecord, PinPolicy as RegistryPinPolicy, PinStatus,
            ProviderIngestCompletionAuthorityV1, ProviderIngestCompletionSignerPolicyV1,
            ProviderIngestFinalizedAnchorV1, ReplicationOrderCompletionRecord, ReplicationOrderId,
            ReplicationOrderRecord, ReplicationOrderStatus, StorageClass,
        },
        proof_ledger::{
            PROOF_OUTCOME_RECORD_VERSION_V1, PROOF_OUTCOME_SIGNER_POLICY_VERSION_V1,
            PdpOutcomeProjectionV1, ProofOutcomeFinalizedCursorV1, ProofOutcomeRecordV1,
            ProofOutcomeSignerPolicyV1,
        },
    },
};
use iroha_executor_data_model::permission::sorafs::CanManageSorafsProofOutcomePolicy;
use iroha_primitives::json::Json;
use iroha_test_samples::gen_account_in;
use norito::to_bytes;
use rand::rand_core::{TryCryptoRng, TryRngCore};
use sorafs_manifest::{
    AdvertEndpoint, AdvertSignature, AliasClaim, AvailabilityTier, CapabilityTlv, CapabilityType,
    CouncilSignature, DagCodecId, ENDPOINT_ATTESTATION_VERSION_V1, EndpointAdmissionV1,
    EndpointAttestationKind, EndpointAttestationV1, EndpointKind, EndpointMetadata,
    EndpointMetadataKey, MAX_ADVERT_TTL_SECS, ManifestBuilder, PROVIDER_ADVERT_VERSION_V1,
    PathDiversityPolicy, PinPolicy, ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1,
    ProviderAdmissionProposalV1, ProviderAdvertBodyV1, ProviderAdvertV1, QosHints,
    REPUTATION_PROVIDER_INPUT_VERSION_V1, REPUTATION_PROVIDER_METRICS_VERSION_V1,
    REPUTATION_SCORING_EVIDENCE_VERSION_V1, REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1,
    REPUTATION_TRUSTED_SIGNER_VERSION_V1, RendezvousTopic, ReputationProviderInputV1,
    ReputationProviderMetricsV1, ReputationReserveStageV1, ReputationScoringEvidenceV1,
    ReputationSnapshotSignatureV1, ReputationSnapshotTrustPolicyV1, ReputationTrustedSignerV1,
    ReputationWeightsV1, SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
    SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1, SignatureAlgorithm, SignedReputationSnapshotV1,
    SoraFsAppealFinanceAccountFlowV1, SoraFsAppealFinanceJurorPayoutV1,
    SoraFsAppealFinanceOutcomeV1, SoraFsAppealFinanceReportV1, SoraFsAppealFinanceWeeklyRollupV1,
    StakePointer, TradeEventV1, build_reputation_snapshot,
    capacity::{
        CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, ChunkerCommitmentV1,
        REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1, ReplicationOrderSlaV1,
        ReplicationOrderV1,
    },
    chunker_registry, compute_advert_body_digest, compute_envelope_authorization_digest,
    compute_proposal_digest,
    pdp::{
        PDP_GOVERNANCE_ARCHIVE_VERSION_V1, PdpChallengeV1, PdpGovernanceArchiveV1,
        PdpRejectionReasonV1, PdpTerminalDecisionV1,
    },
    pin_registry::{
        AliasBindingV1, AliasProofBundleV1, alias_merkle_root, alias_proof_signature_digest,
    },
    por::{
        AUDIT_VERDICT_VERSION_V1, AuditOutcomeV1, AuditVerdictV1, POR_CHALLENGE_VERSION_V1,
        POR_PROOF_VERSION_V1, PorChallengeV1, PorProofSampleV1, PorProofV1, PorReportIsoWeek,
        derive_challenge_id, derive_challenge_seed,
    },
    potr::PotrReceiptV1,
    proof_stream::ProofStreamTier,
};
use sorafs_node::{
    FencedPrivacyPublicationReceiptV1, FencedPrivacyPublicationRequestV1,
    FencedTransparencyAuthoritativeHeadReaderV1, FencedTransparencyHeadAncestryProofV1,
    FencedTransparencyPublicationInclusionV1, FencedTransparencyPublishErrorV1,
    FencedTransparencyPublisherV1, FencedTransparencyTargetHeadV1,
    GovernanceDagRuntimeProviderQualificationV1, GovernanceDagRuntimeSigner,
    ModerationQuarantineKeyOperationErrorV1, ModerationQuarantineKeyProviderQualificationV1,
    ModerationQuarantineKeyProviderReadinessErrorV1, ModerationQuarantineKeyWrapper,
    NodeRuntimeDeps, PrivacyCyclePrfOutputV1, PrivacyCyclePrfProviderErrorV1,
    PrivacyCyclePrfProviderV1, PrivacyCyclePrfRequestV1, PrivacyReleaseAnchorErrorV1,
    PrivacyReleaseAnchorHeadV1, PrivacyReleaseAnchorV1, ProductionTransparencyRuntimeProviderV1,
    TransparencyRuntimeProviderBindingV1, TransparencyRuntimeProviderQualificationV1,
    config::{StorageConfig, StorageConfigBuilder},
    reputation::runtime::{
        REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1,
        REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1, ReputationCommittedSnapshotV1,
        ReputationGovernanceDagAcknowledgementV1, ReputationRuntimeError,
    },
};
use std::collections::{BTreeMap, HashSet};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt as _;

use super::*;
use crate::{
    AppState, build_sorafs_gateway_security, mk_app_state_for_tests, sorafs,
    sorafs::{
        StreamTokenIssuer, StreamTokenRuntimeSigner, StreamTokenRuntimeSignerProbeErrorV1,
        StreamTokenRuntimeSignerQualificationV1, StreamTokenSigningError,
        registry::{
            RegistryCreditLedgerEntry, RegistryDeclaration, RegistryDispute, RegistryFeeLedgerEntry,
        },
    },
    tests_runtime_handlers::{mk_app_state_for_tests_with_world, signed_app_headers},
    utils::extractors::JsonOnly,
};

#[test]
fn finalized_capacity_worker_preserves_bounded_restart_semantics() {
    let source = include_str!("../../../api.rs");
    let projection_start = source
        .find("fn reconcile_sorafs_capacity_projection")
        .expect("capacity projection reconciler");
    let worker_start = source
        .find("pub(crate) fn spawn_sorafs_capacity_reconciler_worker")
        .expect("capacity projection worker");
    let projection = &source[projection_start..worker_start];
    let pending_filter = projection
        .find("ReplicationOrderStatus::Pending")
        .expect("pending-order filter");
    let clone = projection
        .find("record.clone()")
        .expect("bounded record clone");
    assert!(
        pending_filter < clone,
        "historical replication orders must be filtered before cloning"
    );

    let worker_end = source[worker_start..]
        .find("handle_get_sorafs_storage_state")
        .map(|offset| worker_start + offset)
        .expect("next capacity handler");
    let worker = &source[worker_start..worker_end];
    assert!(worker.contains("capacity_finalized_cursor()"));
    assert!(worker.contains("Ok(Some(_))"));
    assert!(worker.contains("CapacityReconcileModeV1::Advance"));
    assert!(worker.contains("Ok(None)"));
    assert!(worker.contains("CapacityReconcileModeV1::FullRebuild"));
}

struct FixedProofTokenRng {
    byte: u8,
}

impl TryRngCore for FixedProofTokenRng {
    type Error = core::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_le_bytes([self.byte; 4]))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from_le_bytes([self.byte; 8]))
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        dest.fill(self.byte);
        Ok(())
    }
}

impl TryCryptoRng for FixedProofTokenRng {}

struct ApiTestGovernanceDagSigner {
    key_pair: KeyPair,
}

impl std::fmt::Debug for ApiTestGovernanceDagSigner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApiTestGovernanceDagSigner")
            .finish_non_exhaustive()
    }
}

impl ApiTestGovernanceDagSigner {
    const HANDLE: &'static str = "pkcs11:governance-dag:torii-api-primary";
    const PEER_ID: &'static [u8] = b"12D3KooWToriiApiTestGovernancePublisher";

    fn new() -> Self {
        Self {
            key_pair: KeyPair::try_from_seed(vec![0x4D; 32], Algorithm::Ed25519)
                .expect("derive Torii API Governance DAG signer"),
        }
    }

    fn public_key_bytes(&self) -> [u8; 32] {
        let (algorithm, bytes) = self
            .key_pair
            .public_key()
            .try_to_bytes()
            .expect("serialize Torii API Governance DAG public key");
        assert_eq!(algorithm, Algorithm::Ed25519);
        bytes.try_into().expect("Ed25519 public key width")
    }

    fn expected_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
        GovernanceDagRuntimeProviderQualificationV1::new(1, [0x85; 32])
    }
}

impl GovernanceDagRuntimeSigner for ApiTestGovernanceDagSigner {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(Self::expected_qualification())
    }

    fn publisher_peer_id(&self) -> &[u8] {
        Self::PEER_ID
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key_bytes()
    }

    fn sign(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        IrohaSignature::try_new(self.key_pair.private_key(), payload)
            .map_err(|_| "Torii API test Governance DAG signing failed".to_owned())?
            .payload()
            .try_into()
            .map_err(|_| "Torii API test Governance DAG signature width changed".to_owned())
    }
}

#[derive(Debug, Default)]
struct ApiTestFencedPrivacyState {
    head: Option<FencedTransparencyTargetHeadV1>,
    publications:
        BTreeMap<([u8; 32], [u8; 16]), ([u8; 32], [u8; 32], FencedTransparencyTargetHeadV1)>,
    receipts: BTreeMap<
        [u8; 32],
        (
            FencedPrivacyPublicationRequestV1,
            FencedPrivacyPublicationReceiptV1,
        ),
    >,
    history: Vec<FencedTransparencyTargetHeadV1>,
}

#[derive(Default)]
struct ApiTestFencedPrivacyProvider {
    state: Mutex<ApiTestFencedPrivacyState>,
}

impl std::fmt::Debug for ApiTestFencedPrivacyProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApiTestFencedPrivacyProvider")
            .finish_non_exhaustive()
    }
}

impl ApiTestFencedPrivacyProvider {
    const HANDLE: &'static str = "governance-cas:transparency:torii-api-primary";

    fn expected_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
        GovernanceDagRuntimeProviderQualificationV1::new(1, [0x86; 32])
    }
}

impl FencedTransparencyPublisherV1 for ApiTestFencedPrivacyProvider {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(Self::expected_qualification())
    }

    fn compare_and_append_privacy(
        &self,
        request: &FencedPrivacyPublicationRequestV1,
    ) -> Result<FencedPrivacyPublicationReceiptV1, FencedTransparencyPublishErrorV1> {
        request.validate()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| FencedTransparencyPublishErrorV1::Ambiguous)?;
        if let Some((retained_request, receipt)) = state.receipts.get(&request.request_digest()) {
            return if retained_request == request {
                Ok(receipt.clone())
            } else {
                Err(FencedTransparencyPublishErrorV1::InvalidRequest)
            };
        }
        if let Some((idempotency_digest, payload_digest, included_head)) = state
            .publications
            .get(&request.publication_scope())
            .copied()
        {
            if idempotency_digest != request.publication_idempotency_digest()
                || payload_digest != request.payload_digest()
            {
                return Err(FencedTransparencyPublishErrorV1::PublicationConflict);
            }
            let readback_head = state
                .head
                .ok_or(FencedTransparencyPublishErrorV1::InvalidReceipt)?;
            let receipt = FencedPrivacyPublicationReceiptV1::from_verified_existing(
                request,
                Self::HANDLE,
                Self::expected_qualification(),
                included_head,
                readback_head,
            )?;
            state
                .receipts
                .insert(request.request_digest(), (request.clone(), receipt.clone()));
            return Ok(receipt);
        }
        if state.head != request.expected_authoritative_head() {
            return Err(FencedTransparencyPublishErrorV1::CompareConflict);
        }
        if request.fencing_token()
            <= state
                .head
                .map_or(0, FencedTransparencyTargetHeadV1::fencing_floor)
        {
            return Err(FencedTransparencyPublishErrorV1::StaleFencingToken);
        }
        let receipt = FencedPrivacyPublicationReceiptV1::from_verified_append(
            request,
            Self::HANDLE,
            Self::expected_qualification(),
        )?;
        state.head = Some(receipt.included_head());
        state.history.push(receipt.included_head());
        state.publications.insert(
            request.publication_scope(),
            (
                request.publication_idempotency_digest(),
                request.payload_digest(),
                receipt.included_head(),
            ),
        );
        state
            .receipts
            .insert(request.request_digest(), (request.clone(), receipt.clone()));
        Ok(receipt)
    }
}

fn api_test_fenced_privacy_digest_head(
    hasher: &mut blake3::Hasher,
    head: Option<FencedTransparencyTargetHeadV1>,
) {
    match head {
        Some(head) => {
            hasher.update(&[1]);
            hasher.update(&head.generation().to_le_bytes());
            hasher.update(&head.head_digest());
            hasher.update(&head.fencing_floor().to_le_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
}

impl FencedTransparencyAuthoritativeHeadReaderV1 for ApiTestFencedPrivacyProvider {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(Self::expected_qualification())
    }

    fn read_authoritative_head_with_ancestry(
        &self,
        required_ancestors: &[FencedTransparencyTargetHeadV1],
        required_publications: &[FencedTransparencyPublicationInclusionV1],
    ) -> Result<FencedTransparencyHeadAncestryProofV1, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "fused privacy target state is unavailable".to_owned())?;
        let current_index = state
            .head
            .map(|head| {
                state
                    .history
                    .iter()
                    .position(|candidate| *candidate == head)
                    .ok_or_else(|| "fused privacy target ancestry is unavailable".to_owned())
            })
            .transpose()?;
        for ancestor in required_ancestors {
            let ancestor_index = state
                .history
                .iter()
                .position(|candidate| candidate == ancestor)
                .ok_or_else(|| "fused privacy target ancestry is unavailable".to_owned())?;
            if current_index.is_none_or(|current| ancestor_index > current) {
                return Err("fused privacy target ancestry is unavailable".to_owned());
            }
        }
        for publication in required_publications {
            if !state.publications.values().any(
                |(publication_idempotency_digest, payload_digest, included_head)| {
                    *publication_idempotency_digest == publication.publication_idempotency_digest()
                        && *payload_digest == publication.payload_digest()
                        && *included_head == publication.included_head()
                },
            ) {
                return Err("fused privacy publication inclusion is unavailable".to_owned());
            }
        }

        let mut hasher = blake3::Hasher::new();
        hasher.update(b"sorafs.torii.api.fenced-head-ancestry-proof.v1");
        api_test_fenced_privacy_digest_head(&mut hasher, state.head);
        for ancestor in required_ancestors {
            api_test_fenced_privacy_digest_head(&mut hasher, Some(*ancestor));
        }
        for publication in required_publications {
            hasher.update(&publication.publication_idempotency_digest());
            hasher.update(&publication.payload_digest());
            api_test_fenced_privacy_digest_head(&mut hasher, Some(publication.included_head()));
        }
        FencedTransparencyHeadAncestryProofV1::try_new(
            state.head,
            required_ancestors.to_vec(),
            required_publications.to_vec(),
            *hasher.finalize().as_bytes(),
        )
        .map_err(|_| "fused privacy target ancestry proof is malformed".to_owned())
    }
}

fn with_test_fenced_privacy_runtime(runtime_deps: NodeRuntimeDeps) -> NodeRuntimeDeps {
    let provider = Arc::new(ApiTestFencedPrivacyProvider::default());
    let publisher: Arc<dyn FencedTransparencyPublisherV1> = provider.clone();
    let head_reader: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> = provider;
    runtime_deps
        .with_fenced_transparency_publisher(publisher)
        .with_fenced_transparency_head_reader(head_reader)
}

fn node_with_test_governance_publisher(
    builder: StorageConfigBuilder,
    runtime_deps: NodeRuntimeDeps,
) -> sorafs_node::NodeHandle {
    let signer = Arc::new(ApiTestGovernanceDagSigner::new());
    let config = builder
        .governance_dag_publisher_peer_id(Some(
            String::from_utf8(ApiTestGovernanceDagSigner::PEER_ID.to_vec())
                .expect("test peer id is UTF-8"),
        ))
        .governance_dag_signer_handle(Some(ApiTestGovernanceDagSigner::HANDLE.to_owned()))
        .governance_dag_signer_qualification(Some(
            ApiTestGovernanceDagSigner::expected_qualification(),
        ))
        .governance_dag_publisher_public_key_hex(Some(hex::encode(signer.public_key())))
        .build();
    sorafs_node::NodeHandle::try_new_with_runtime_deps(
        config,
        runtime_deps.with_governance_dag_signer(signer),
    )
    .expect("initialise runtime-signed test Governance DAG publisher")
}

fn valid_transparency_proof_token_verify_request(
    rng_byte: u8,
) -> TransparencyProofTokenVerifyRequestDto {
    let signing = SigningKey::from_bytes(&[0x47; 32]);
    let verifying = signing.verifying_key();
    let digest_key = ProofTokenDigestKey::new([0x22; 32]);
    let evidence_digest = [0x44; 32];
    let entries = ["denylist/global"];
    let issued_at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut rng = FixedProofTokenRng { byte: rng_byte };
    let token = ProofToken::mint(
        &mut rng,
        &digest_key,
        &signing,
        &iroha_crypto::sorafs::proof_token::ProofTokenParams {
            moderation: ProofTokenModerationAction::Block,
            entry_ids: &entries,
            evidence_digest: &evidence_digest,
            issued_at,
            expires_at: None,
        },
    )
    .expect("mint proof token");
    TransparencyProofTokenVerifyRequestDto {
        token_b64: token.encode_base64(),
        verifying_key_hex: hex::encode(verifying.to_bytes()),
        evidence_digest_hex: Some(hex::encode(evidence_digest)),
        digest_key_hex: Some(hex::encode([0x22; 32])),
        now_unix: Some(1_700_000_120),
    }
}

async fn verify_transparency_proof_token(
    app: SharedAppState,
    headers: HeaderMap,
    request: TransparencyProofTokenVerifyRequestDto,
) -> Response {
    handle_post_sorafs_transparency_token_verify(
        State(app),
        headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))),
        JsonOnly(request),
    )
    .await
}

fn transparency_proof_token_issuance_request(
    rng_byte: u8,
) -> TransparencyProofTokenIssuanceRequestDto {
    let signing = SigningKey::from_bytes(&[0x47; 32]);
    let verifying = signing.verifying_key();
    let digest_key = ProofTokenDigestKey::new([0x22; 32]);
    let evidence_digest = [0x44; 32];
    let entries = ["denylist/global", "case/42"];
    let issued_at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let expires_at = issued_at + Duration::from_secs(900);
    let mut rng = FixedProofTokenRng { byte: rng_byte };
    let token = ProofToken::mint(
        &mut rng,
        &digest_key,
        &signing,
        &iroha_crypto::sorafs::proof_token::ProofTokenParams {
            moderation: ProofTokenModerationAction::RateLimit,
            entry_ids: &entries,
            evidence_digest: &evidence_digest,
            issued_at,
            expires_at: Some(expires_at),
        },
    )
    .expect("mint proof token issuance token");
    TransparencyProofTokenIssuanceRequestDto {
        token_b64: token.encode_base64(),
        signer_key_hex: hex::encode(verifying.to_bytes()),
        evidence_digest_hex: Some(hex::encode(evidence_digest)),
        policy_digest_hex: Some(hex::encode([0x55; 32])),
        metadata: Some(vec![
            TransparencyLedgerMetadataDto {
                key: "feed".to_string(),
                value: "torii".to_string(),
            },
            TransparencyLedgerMetadataDto {
                key: "source".to_string(),
                value: "unit-test".to_string(),
            },
        ]),
    }
}

fn proof_token_issuance_body(request: TransparencyProofTokenIssuanceRequestDto) -> Bytes {
    Bytes::from(norito::json::to_vec(&request).expect("encode proof-token issuance request"))
}

async fn collect_body_bytes(body: axum::body::Body, context: &str) -> Bytes {
    body::to_bytes(body, usize::MAX)
        .await
        .unwrap_or_else(|error| panic!("{context}: {error}"))
}

async fn response_json(response: Response, context: &str) -> Value {
    let bytes = collect_body_bytes(response.into_body(), context).await;
    norito::json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("{context}: decode response JSON: {error}"))
}

async fn assert_json_response(
    response: Response,
    expected_status: StatusCode,
    context: &str,
) -> Value {
    assert_eq!(response.status(), expected_status);
    response_json(response, context).await
}

async fn ok_json(response: Response, context: &str) -> Value {
    assert_json_response(response, StatusCode::OK, context).await
}

async fn accepted_json(response: Response, context: &str) -> Value {
    assert_json_response(response, StatusCode::ACCEPTED, context).await
}

async fn assert_json_error(
    response: Response,
    expected_status: StatusCode,
    context: &str,
    expected_error: &str,
) -> Value {
    let value = assert_json_response(response, expected_status, context).await;
    assert_eq!(value.get("error").json_str(), Some(expected_error));
    value
}

async fn assert_manifest_envelope_required(response: Response, context: &str) {
    assert_json_error(
        response,
        StatusCode::PRECONDITION_REQUIRED,
        context,
        "manifest_envelope_required",
    )
    .await;
}

fn read_governance_publish_index(temp_dir: &TempDir) -> (std::path::PathBuf, Value) {
    let path = temp_dir
        .path()
        .join("governance")
        .join(GOVERNANCE_DAG_PUBLISH_INDEX_FILE);
    let index = norito::json::from_slice(&fs::read(&path).expect("read publish index"))
        .expect("decode publish index");
    (path, index)
}

fn write_json_fixture(path: &std::path::Path, value: &Value, context: &str) {
    let bytes = norito::json::to_vec(value)
        .unwrap_or_else(|error| panic!("{context}: encode JSON: {error}"));
    fs::write(path, bytes).unwrap_or_else(|error| panic!("{context}: write JSON: {error}"));
}

#[derive(Clone, Copy)]
enum CachedRoute {
    Dashboard,
    Publish,
    Cycles,
    Tokens,
    Explorer,
    Reports,
    Rollups,
    Receipts,
    CarQueue,
    Runtime,
}

impl CachedRoute {
    async fn request(self, app: SharedAppState, headers: HeaderMap) -> Response {
        let state = State(app);
        let query = axum::extract::RawQuery(None);
        match self {
            Self::Dashboard => handle_get_sorafs_governance_dag_dashboard(state, headers).await,
            Self::Publish => {
                handle_get_sorafs_governance_dag_publish_index(state, headers, query).await
            }
            Self::Cycles => handle_get_sorafs_transparency_cycles(state, headers, query).await,
            Self::Tokens => {
                handle_get_sorafs_transparency_token_issuances(state, headers, query).await
            }
            Self::Explorer => handle_get_sorafs_transparency_explorer(state, headers, query).await,
            Self::Reports => handle_get_sorafs_appeal_finance_reports(state, headers, query).await,
            Self::Rollups => {
                handle_get_sorafs_appeal_finance_weekly_rollups(state, headers, query).await
            }
            Self::Receipts => {
                handle_get_sorafs_appeal_finance_settlement_receipts(state, headers, query).await
            }
            Self::CarQueue => handle_get_sorafs_governance_dag_car_queue(state, headers).await,
            Self::Runtime => handle_get_sorafs_governance_dag_runtime(state, headers).await,
        }
    }
}

async fn governance_cached_json(
    app: &SharedAppState,
    route: CachedRoute,
    context: &str,
) -> (Value, HeaderValue) {
    let response = route.request(app.clone(), HeaderMap::new()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_header_name(
        response.headers(),
        CACHE_CONTROL,
        GOVERNANCE_DAG_CACHE_CONTROL,
    );
    let etag = response
        .headers()
        .get(ETAG)
        .cloned()
        .expect("response etag");
    let value = response_json(response, context).await;

    let mut headers = HeaderMap::new();
    headers.insert(IF_NONE_MATCH, etag.clone());
    let response = route.request(app.clone(), headers).await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers().get(ETAG), Some(&etag));
    (value, etag)
}

trait JsonOptionExt<'a> {
    fn json_str(self) -> Option<&'a str>;
    fn json_u64(self) -> Option<u64>;
    fn json_bool(self) -> Option<bool>;
    fn json_array(self) -> Option<&'a Vec<Value>>;
    fn json_object(self) -> Option<&'a Map>;
}

impl<'a> JsonOptionExt<'a> for Option<&'a Value> {
    fn json_str(self) -> Option<&'a str> {
        self.and_then(Value::as_str)
    }

    fn json_u64(self) -> Option<u64> {
        self.and_then(Value::as_u64)
    }

    fn json_bool(self) -> Option<bool> {
        self.and_then(Value::as_bool)
    }

    fn json_array(self) -> Option<&'a Vec<Value>> {
        self.and_then(Value::as_array)
    }

    fn json_object(self) -> Option<&'a Map> {
        self.and_then(Value::as_object)
    }
}

trait JsonFieldLookup {
    fn json_field(&self, key: &str) -> Option<&Value>;
}

impl JsonFieldLookup for Value {
    fn json_field(&self, key: &str) -> Option<&Value> {
        self.get(key)
    }
}

impl JsonFieldLookup for Map {
    fn json_field(&self, key: &str) -> Option<&Value> {
        self.get(key)
    }
}

impl<T: JsonFieldLookup + ?Sized> JsonFieldLookup for &T {
    fn json_field(&self, key: &str) -> Option<&Value> {
        (*self).json_field(key)
    }
}

fn assert_value_str(actual: &Value, key: &str, expected: &str) {
    assert_eq!(actual.get(key).json_str(), Some(expected));
}

fn assert_schema(actual: &Value, expected: &str) {
    assert_value_str(actual, "schema", expected);
}

fn assert_map_str(actual: &Map, key: &str, expected: &str) {
    assert_eq!(actual.get(key).json_str(), Some(expected));
}

fn assert_value_u64(actual: &Value, key: &str, expected: u64) {
    assert_eq!(actual.get(key).json_u64(), Some(expected));
}

fn assert_map_u64(actual: &Map, key: &str, expected: u64) {
    assert_eq!(actual.get(key).json_u64(), Some(expected));
}

fn assert_value_bool(actual: &Value, key: &str, expected: bool) {
    assert_eq!(actual.get(key).json_bool(), Some(expected));
}

fn assert_value_array_len(actual: &Value, key: &str, expected: usize) {
    assert_eq!(actual.get(key).json_array().map(Vec::len), Some(expected));
}

fn json_path<'a>(root: &'a impl JsonFieldLookup, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let mut value = root.json_field(first)?;
    for key in rest {
        value = value.get(*key)?;
    }
    Some(value)
}

fn json_first_path<'a>(root: &'a impl JsonFieldLookup, path: &[&str]) -> Option<&'a Value> {
    let (array_key, rest) = path.split_first()?;
    let mut value = root.json_field(array_key)?.as_array()?.first()?;
    for key in rest {
        value = value.get(*key)?;
    }
    Some(value)
}

fn assert_json_path_str(root: &impl JsonFieldLookup, path: &[&str], expected: &str) {
    assert_eq!(json_path(root, path).json_str(), Some(expected), "{path:?}");
}

fn assert_json_path_u64(root: &impl JsonFieldLookup, path: &[&str], expected: u64) {
    assert_eq!(json_path(root, path).json_u64(), Some(expected), "{path:?}");
}

fn assert_json_path_bool(root: &impl JsonFieldLookup, path: &[&str], expected: bool) {
    assert_eq!(
        json_path(root, path).json_bool(),
        Some(expected),
        "{path:?}"
    );
}

fn assert_json_first_path_str(root: &impl JsonFieldLookup, path: &[&str], expected: &str) {
    assert_eq!(
        json_first_path(root, path).json_str(),
        Some(expected),
        "{path:?}"
    );
}

fn header_text<'a>(
    headers: &'a HeaderMap,
    name: impl axum::http::header::AsHeaderName,
) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn assert_header_name(headers: &HeaderMap, name: HeaderName, expected: &str) {
    assert_eq!(header_text(headers, name), Some(expected));
}

fn assert_header_str(headers: &HeaderMap, name: &str, expected: &str) {
    assert_eq!(header_text(headers, name), Some(expected));
}

fn assert_ech_tls_state(headers: &HeaderMap) {
    let tls_state = header_text(headers, HeaderName::from_static(SORA_TLS_STATE_HEADER))
        .expect("TLS state header present");
    assert!(
        tls_state.starts_with("ech-"),
        "unexpected TLS state header: {tls_state}"
    );
}

fn assert_json_u64_fields(actual: &impl JsonFieldLookup, expected: &[(&str, u64)]) {
    for &(key, value) in expected {
        assert_eq!(actual.json_field(key).json_u64(), Some(value), "{key}");
    }
}

fn assert_json_str_fields(actual: &impl JsonFieldLookup, expected: &[(&str, &str)]) {
    for &(key, value) in expected {
        assert_eq!(actual.json_field(key).json_str(), Some(value), "{key}");
    }
}

fn assert_appeal_settlement_status(actual: &Value) {
    assert_json_str_fields(
        actual,
        &[
            (
                "deposit_api",
                "enabled_canonical_auth_durable_finalized_asset_lock_forwarder_status_confirmation",
            ),
            ("settlement_plan_api", "enabled"),
            (
                "settlement_execution_api",
                "enabled_canonical_auth_plan_only_durable_forwarder_handoff",
            ),
            (
                "settlement_reconciliation_api",
                "enabled_canonical_auth_runtime_asset_lock_reconciliation_digest",
            ),
            (
                "settlement_submission_api",
                "enabled_canonical_auth_runtime_signer_durable_finalized_next_step_forwarder",
            ),
        ],
    );
}

fn assert_json_bool_fields(actual: &impl JsonFieldLookup, expected: &[(&str, bool)]) {
    for &(key, value) in expected {
        assert_eq!(actual.json_field(key).json_bool(), Some(value), "{key}");
    }
}

fn assert_json_array_lengths(actual: &impl JsonFieldLookup, expected: &[(&str, usize)]) {
    for &(key, length) in expected {
        assert_eq!(
            actual.json_field(key).json_array().map(Vec::len),
            Some(length),
            "{key}"
        );
    }
}

async fn assert_capability_refusal(response: Response, reason: &str, provider_id_hex: &str) {
    let value = assert_json_error(
        response,
        StatusCode::PRECONDITION_FAILED,
        "collect capability refusal body",
        reason,
    )
    .await;
    let details = value
        .get("details")
        .json_object()
        .expect("capability refusal details");
    assert_json_str_fields(
        details,
        &[
            ("provider_id_hex", provider_id_hex),
            ("capability", "chunk_range_fetch"),
        ],
    );
}

fn assert_bounded_json_array(
    value: &Value,
    array_key: &str,
    total_key: &str,
    returned_key: &str,
    total: u64,
    returned: u64,
    limit: u64,
    truncated_key: &str,
    truncated: bool,
) {
    assert_eq!(value.get(total_key).json_u64(), Some(total));
    assert_eq!(value.get(returned_key).json_u64(), Some(returned));
    assert_eq!(value.get("limit").json_u64(), Some(limit));
    assert_eq!(value.get(truncated_key).json_bool(), Some(truncated));
    assert_eq!(
        value.get(array_key).json_array().map(Vec::len),
        Some(returned as usize)
    );
}

fn assert_file_page(value: &Value, total: u64, returned: u64, limit: u64, truncated: bool) {
    assert_bounded_json_array(
        value,
        "files",
        "file_count",
        "returned_file_count",
        total,
        returned,
        limit,
        "truncated_files",
        truncated,
    );
}

fn assert_single_entry_page(value: &Value, total_key: &str, returned_key: &str) {
    assert_bounded_json_array(
        value,
        "entries",
        total_key,
        returned_key,
        2,
        1,
        1,
        "truncated",
        true,
    );
}

fn assert_governance_lookup_page(value: &Value, entries_key: &str) {
    assert_eq!(value.get("count").json_u64(), Some(2));
    assert_eq!(value.get("returned_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated").json_bool(), Some(true));
    assert_eq!(value.get(entries_key).json_array().map(Vec::len), Some(1));
}

fn unique_app_state(app: SharedAppState) -> AppState {
    Arc::try_unwrap(app).unwrap_or_else(|_| panic!("test requires unique app state"))
}

fn install_test_node(app: &mut SharedAppState, node: sorafs_node::NodeHandle) {
    let inner = Arc::get_mut(app).expect("unique app state");
    inner.sorafs_node = node;
    #[cfg(feature = "telemetry")]
    {
        inner.telemetry = isolated_test_telemetry();
    }
}

fn rebuild_test_gateway_security(app: &mut AppState) {
    let components = build_sorafs_gateway_security(
        &app.sorafs_gateway_config,
        app.sorafs_admission.clone(),
        None,
        None,
    );
    app.sorafs_gateway_policy = Some(Arc::clone(&components.policy));
    app.sorafs_gateway_tls_state = Some(Arc::clone(&components.tls_state));
}

#[tokio::test]
async fn sorafs_storage_peer_discovery_returns_configured_publish_urls() {
    let mut state = mk_app_state_for_tests();
    Arc::get_mut(&mut state)
        .expect("unique app state")
        .sorafs_publish_discovery = iroha_config::parameters::actual::SorafsPublishDiscovery {
        gateway_base_url: Some("https://taira.sora.org".to_string()),
        pin_torii_urls: vec![
            "https://taira-validator-1.sora.org".to_string(),
            "https://taira-validator-2.sora.org".to_string(),
            "https://taira-validator-3.sora.org".to_string(),
        ],
    };

    let response =
        handle_get_sorafs_storage_peers(State(state.clone()), axum::extract::RawQuery(None)).await;
    let value = ok_json(response, "read peer discovery response").await;
    assert_value_str(&value, "gateway_base_url", "https://taira.sora.org");
    let urls = value
        .get("pin_torii_urls")
        .json_array()
        .expect("pin URL array");
    assert_eq!(urls.len(), 3);
    assert_eq!(
        urls.first().json_str(),
        Some("https://taira-validator-1.sora.org")
    );
    assert_eq!(value.get("count").json_u64(), Some(3));
    assert_eq!(value.get("returned_count").json_u64(), Some(3));
    assert_eq!(value.get("limit").json_u64(), Some(50));
    assert_eq!(value.get("truncated").json_bool(), Some(false));

    let response = handle_get_sorafs_storage_peers(
        State(state),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "read capped peer discovery response").await;
    let urls = value
        .get("pin_torii_urls")
        .json_array()
        .expect("capped pin URL array");
    assert_eq!(urls.len(), 1);
    assert_eq!(value.get("count").json_u64(), Some(3));
    assert_eq!(value.get("returned_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated").json_bool(), Some(true));
}

fn json_fixture(source: &str, replacements: &[(&str, Value)]) -> Value {
    fn replace(value: &mut Value, replacements: &[(&str, Value)]) {
        match value {
            Value::String(current) => {
                if let Some((_, replacement)) = replacements
                    .iter()
                    .find(|(marker, _)| current.as_str() == *marker)
                {
                    *value = replacement.clone();
                }
            }
            Value::Array(values) => {
                for value in values {
                    replace(value, replacements);
                }
            }
            Value::Object(values) => {
                let mut replaced = Map::new();
                for (key, mut value) in std::mem::take(values) {
                    replace(&mut value, replacements);
                    let key = replacements
                        .iter()
                        .find_map(|(marker, replacement)| {
                            (key == *marker).then(|| replacement.as_str().map(str::to_owned))
                        })
                        .flatten()
                        .unwrap_or(key);
                    replaced.insert(key, value);
                }
                *values = replaced;
            }
            _ => {}
        }
    }

    let mut fixture = norito::json::from_str(source).expect("decode JSON fixture");
    replace(&mut fixture, replacements);
    fixture
}

fn governance_json_fixture(source: &str, governance_dir: &std::path::Path) -> Vec<u8> {
    let fixture = json_fixture(
        source,
        &[(
            "__GOVERNANCE_ROOT__",
            Value::from(governance_dir.display().to_string()),
        )],
    );
    norito::json::to_vec(&fixture).expect("encode governance JSON fixture")
}

fn sorafs_app_state_with_governance_fixture(
    file_name: &str,
    source: &str,
    canonical_root: bool,
) -> (SharedAppState, TempDir) {
    let mut app = mk_app_state_for_tests();
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_root = if canonical_root {
        temp_dir
            .path()
            .canonicalize()
            .expect("canonicalize governance fixture temp dir")
    } else {
        temp_dir.path().to_path_buf()
    };
    let governance_dir = temp_root.join("governance");
    fs::create_dir_all(&governance_dir).expect("create governance dir");
    fs::write(
        governance_dir.join(file_name),
        governance_json_fixture(source, &governance_dir),
    )
    .expect("write governance JSON fixture");
    let node = node_with_test_governance_publisher(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(temp_root.join("storage"))
            .governance_dir(Some(governance_dir)),
        NodeRuntimeDeps::default(),
    );
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .sorafs_node = node;
    (app, temp_dir)
}

fn sorafs_app_state_with_governance_mirror() -> (SharedAppState, TempDir, String, String) {
    let (app, temp_dir) = sorafs_app_state_with_governance_fixture(
        GOVERNANCE_DAG_MIRROR_INDEX_FILE,
        include_str!("../../../../../tests/fixtures/sorafs_api/governance_mirror_index.json"),
        false,
    );
    let block_cid_hex = "11".repeat(32);
    let node_cid_hex = "22".repeat(32);
    (app, temp_dir, block_cid_hex, node_cid_hex)
}

fn sorafs_app_state_with_governance_publish_index() -> (SharedAppState, TempDir, String) {
    let (app, temp_dir) = sorafs_app_state_with_governance_fixture(
        GOVERNANCE_DAG_PUBLISH_INDEX_FILE,
        include_str!("../../../../../tests/fixtures/sorafs_api/governance_publish_index.json"),
        true,
    );
    let digest_hex = "aa".repeat(32);
    (app, temp_dir, digest_hex)
}

fn transparency_publication_fixture() -> ModerationLedgerCyclePublicationV1 {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_LEDGER_ENTRY_VERSION_V1, ModerationLedgerEntryKindV1, ModerationLedgerEntryV1,
        ModerationLedgerMetadataV1,
    };

    let cycle_id = [0xAC; 16];
    let entries = vec![
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x31; 16],
            sequence: 0,
            occurred_at_unix: 1_800_000_010,
            kind: ModerationLedgerEntryKindV1::GarEnforcementReceipt,
            subject: "gar:receipt:31".to_string(),
            subject_digest: [0xA1; 32],
            payload_digest: [0xB1; 32],
            summary_digest: [0xC1; 32],
            policy_digest: Some([0xD1; 32]),
            evidence_uris: vec!["sora://transparency/31".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "action".to_string(),
                value: "deny".to_string(),
            }],
        },
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x32; 16],
            sequence: 1,
            occurred_at_unix: 1_800_000_020,
            kind: ModerationLedgerEntryKindV1::AppealOutcome,
            subject: "appeal:case:32".to_string(),
            subject_digest: [0xA2; 32],
            payload_digest: [0xB2; 32],
            summary_digest: [0xC2; 32],
            policy_digest: None,
            evidence_uris: vec!["sora://transparency/32".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "outcome".to_string(),
                value: "uphold".to_string(),
            }],
        },
    ];
    ModerationLedgerCyclePublicationV1::from_entries(
        cycle_id,
        1_800_000_000,
        1_800_000_060,
        1_800_000_070,
        None,
        &entries,
    )
    .expect("transparency publication fixture")
}

fn sorafs_app_state_with_transparency_publication()
-> (SharedAppState, TempDir, String, String, String) {
    let mut app = mk_app_state_for_tests();
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let governance_dir = temp_dir.path().join("governance");
    fs::create_dir_all(&governance_dir).expect("create governance dir");

    let publication = transparency_publication_fixture();
    let encoded = norito::to_bytes(&publication).expect("encode transparency publication");
    let digest_hex = hex::encode(blake3_hash(&encoded).as_bytes());
    let cycle_id_hex = hex::encode(publication.block.cycle_id);
    let entry_id_hex = hex::encode(publication.proofs[0].entry.entry_id);
    let block_hash_hex = hex::encode(publication.block.block_hash().expect("block hash fixture"));
    let publication_hash_hex = hex::encode(
        publication
            .publication_hash()
            .expect("publication hash fixture"),
    );

    let relative_encoded = format!("transparency/ledger/{cycle_id_hex}/{digest_hex}.to");
    let relative_json = format!("transparency/ledger/{cycle_id_hex}/{digest_hex}.json");
    let encoded_path = governance_dir.join(&relative_encoded);
    fs::create_dir_all(encoded_path.parent().expect("encoded parent"))
        .expect("create transparency dir");
    fs::write(&encoded_path, &encoded).expect("write transparency publication");
    fs::write(
        governance_dir.join(&relative_json),
        br#"{"schema":"sorafs.transparency.test_sidecar.v1"}"#,
    )
    .expect("write transparency sidecar");

    let index = json_fixture(
        include_str!("../../../../../tests/fixtures/sorafs_api/transparency_publish_index.json"),
        &[
            (
                "__GOVERNANCE_ROOT__",
                Value::from(governance_dir.display().to_string()),
            ),
            ("__ENCODED_BLAKE3_KEY__", Value::from(digest_hex.clone())),
            ("__ENCODED_BLAKE3__", Value::from(digest_hex.clone())),
            ("__ENCODED_PATH__", Value::from(relative_encoded)),
            ("__JSON_PATH__", Value::from(relative_json)),
            ("__ENCODED_LEN__", Value::from(encoded.len() as u64)),
            ("__CYCLE_ID_HEX__", Value::from(cycle_id_hex.clone())),
            (
                "__CYCLE_START_UNIX__",
                Value::from(publication.block.cycle_start_unix),
            ),
            (
                "__CYCLE_END_UNIX__",
                Value::from(publication.block.cycle_end_unix),
            ),
            (
                "__GENERATED_AT_UNIX__",
                Value::from(publication.block.generated_at_unix),
            ),
            (
                "__ENTRY_COUNT__",
                Value::from(u64::from(publication.block.entry_count)),
            ),
            (
                "__ENTRY_ROOT_HEX__",
                Value::from(hex::encode(publication.block.entry_root)),
            ),
            ("__BLOCK_HASH_HEX__", Value::from(block_hash_hex)),
            (
                "__PUBLICATION_HASH_HEX__",
                Value::from(publication_hash_hex),
            ),
        ],
    );
    write_json_fixture(
        &governance_dir.join(GOVERNANCE_DAG_PUBLISH_INDEX_FILE),
        &index,
        "publish index",
    );

    let node = node_with_test_governance_publisher(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(temp_dir.path().join("storage"))
            .governance_dir(Some(governance_dir)),
        NodeRuntimeDeps::default(),
    );
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .sorafs_node = node;
    (app, temp_dir, cycle_id_hex, entry_id_hex, digest_hex)
}

fn sorafs_app_state_with_governance_car_queue() -> (SharedAppState, TempDir, String, String) {
    let (app, temp_dir) = sorafs_app_state_with_governance_fixture(
        GOVERNANCE_DAG_CAR_QUEUE_FILE,
        include_str!("../../../../../tests/fixtures/sorafs_api/governance_car_queue.json"),
        false,
    );
    let digest_hex = "aa".repeat(32);
    let car_archive_hex = "cc".repeat(32);
    (app, temp_dir, digest_hex, car_archive_hex)
}

fn sorafs_app_state_with_governance_runtime_index()
-> (SharedAppState, TempDir, String, String, String) {
    let (app, temp_dir) = sorafs_app_state_with_governance_fixture(
        GOVERNANCE_DAG_RUNTIME_INDEX_FILE,
        include_str!("../../../../../tests/fixtures/sorafs_api/governance_runtime_index.json"),
        false,
    );
    let digest_hex = "aa".repeat(32);
    let block_cid_hex = "cc".repeat(32);
    let node_cid_hex = "ee".repeat(32);
    (app, temp_dir, digest_hex, block_cid_hex, node_cid_hex)
}

#[tokio::test]
async fn governance_dag_dashboard_head_and_lookups_read_local_mirror() {
    let (app, _temp_dir, block_cid_hex, node_cid_hex) = sorafs_app_state_with_governance_mirror();

    let (value, _) =
        governance_cached_json(&app, CachedRoute::Dashboard, "collect dashboard body").await;
    assert_schema(&value, "sorafs.governance_dag.dashboard.v1");
    assert_eq!(value.get("block_count").json_u64(), Some(1));
    assert_eq!(value.get("first_sequence").json_u64(), Some(7));
    assert_eq!(value.get("last_timestamp").json_u64(), Some(1_800_000_123));
    assert_json_path_u64(&value, &["payload_kind_counts", "checkpoint"], 1);

    let response =
        handle_get_sorafs_governance_dag_head(State(app.clone()), HeaderMap::new()).await;
    let value = ok_json(response, "collect head body").await;
    assert_json_path_str(
        &value,
        &["head", "head_block_cid_hex"],
        block_cid_hex.as_str(),
    );

    let response = handle_get_sorafs_governance_dag_block(
        State(app.clone()),
        HeaderMap::new(),
        Path(block_cid_hex.clone()),
    )
    .await;
    let value = ok_json(response, "collect block lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.block.lookup.v1");
    assert_eq!(value.get("found").json_bool(), Some(true));
    assert_json_path_str(&value, &["block", "block_cid_hex"], block_cid_hex.as_str());

    let response = handle_get_sorafs_governance_dag_node(
        State(app.clone()),
        HeaderMap::new(),
        Path(format!("hex:{node_cid_hex}")),
    )
    .await;
    let value = ok_json(response, "collect node lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.node.lookup.v1");
    assert_json_path_str(&value, &["block", "node_cid_hex"], node_cid_hex.as_str());
}

#[tokio::test]
async fn governance_dag_lookup_rejects_malformed_and_missing_cids() {
    let (app, _temp_dir, _block_cid_hex, _node_cid_hex) = sorafs_app_state_with_governance_mirror();

    let response = handle_get_sorafs_governance_dag_block(
        State(app.clone()),
        HeaderMap::new(),
        Path("not-hex".to_string()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_block(
        State(app.clone()),
        HeaderMap::new(),
        Path("ff".to_string()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response =
        handle_get_sorafs_governance_dag_block(State(app), HeaderMap::new(), Path("ff".repeat(32)))
            .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn governance_dag_publish_index_and_lookups_read_local_index() {
    let (app, _temp_dir, digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, index_etag) =
        governance_cached_json(&app, CachedRoute::Publish, "collect publish index body").await;
    assert_schema(&value, "sorafs.governance_dag.publish_index.v1");
    assert_eq!(value.get("entry_count").json_u64(), Some(6));
    assert_eq!(value.get("indexed_entry_count").json_u64(), Some(6));
    assert_eq!(value.get("returned_entry_count").json_u64(), Some(6));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated_entries").json_bool(), Some(false));
    assert_eq!(
        json_path(&value, &["index", "entries"])
            .json_array()
            .map(Vec::len),
        Some(6)
    );
    assert_json_path_u64(&value, &["payload_kind_counts", "repair_audit"], 1);

    let response = handle_get_sorafs_governance_dag_publish_index(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let capped_etag = response.headers().get(ETAG).cloned().expect("capped etag");
    assert_ne!(index_etag, capped_etag);
    let value = response_json(response, "collect capped publish index body").await;
    assert_eq!(value.get("entry_count").json_u64(), Some(6));
    assert_eq!(value.get("indexed_entry_count").json_u64(), Some(6));
    assert_eq!(value.get("returned_entry_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated_entries").json_bool(), Some(true));
    assert_eq!(
        json_path(&value, &["index", "entries"])
            .json_array()
            .map(Vec::len),
        Some(1)
    );

    let response = handle_get_sorafs_governance_dag_publish_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path(format!("hex:{digest_hex}")),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect digest lookup body").await;
    assert_schema(
        &value,
        "sorafs.governance_dag.publish_index.digest.lookup.v1",
    );
    assert_eq!(value.get("count").json_u64(), Some(1));
    assert_json_first_path_str(&value, &["entries", "payload_kind"], "repair_audit");

    let response = handle_get_sorafs_governance_dag_publish_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("repair_audit".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect kind lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.publish_index.kind.lookup.v1");
    assert_json_first_path_str(&value, &["entries", "encoded_blake3"], digest_hex.as_str());
}

#[tokio::test]
async fn transparency_proof_token_verify_accepts_signature_and_digest() {
    let signing = SigningKey::from_bytes(&[0x47; 32]);
    let verifying = signing.verifying_key();
    let digest_key = ProofTokenDigestKey::new([0x22; 32]);
    let evidence_digest = [0x44; 32];
    let entries = ["denylist/global"];
    let issued_at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let expires_at = issued_at + Duration::from_secs(600);
    let mut rng = FixedProofTokenRng { byte: 0xA7 };
    let token = ProofToken::mint(
        &mut rng,
        &digest_key,
        &signing,
        &iroha_crypto::sorafs::proof_token::ProofTokenParams {
            moderation: ProofTokenModerationAction::Block,
            entry_ids: &entries,
            evidence_digest: &evidence_digest,
            issued_at,
            expires_at: Some(expires_at),
        },
    )
    .expect("mint proof token");
    let request = TransparencyProofTokenVerifyRequestDto {
        token_b64: token.encode_base64(),
        verifying_key_hex: hex::encode(verifying.to_bytes()),
        evidence_digest_hex: Some(hex::encode(evidence_digest)),
        digest_key_hex: Some(hex::encode([0x22; 32])),
        now_unix: Some(1_700_000_120),
    };

    let app = mk_app_state_for_tests();
    let response = verify_transparency_proof_token(app, HeaderMap::new(), request).await;
    let value = ok_json(response, "collect proof-token verification body").await;
    assert_schema(&value, "sorafs.transparency.proof_token_verification.v1");
    assert_eq!(value.get("valid").json_bool(), Some(true));
    assert_eq!(value.get("signature_valid").json_bool(), Some(true));
    assert_eq!(value.get("digest_checked").json_bool(), Some(true));
    assert_eq!(value.get("digest_valid").json_bool(), Some(true));
    assert_eq!(
        value
            .get("entry_ids")
            .json_array()
            .and_then(|entries| entries.first())
            .json_str(),
        Some("denylist/global")
    );
    assert_eq!(value.get("moderation_action").json_str(), Some("block"));
}

#[tokio::test]
async fn transparency_proof_token_verify_reports_invalid_inputs() {
    let signing = SigningKey::from_bytes(&[0x47; 32]);
    let wrong_signing = SigningKey::from_bytes(&[0x48; 32]);
    let digest_key = ProofTokenDigestKey::new([0x22; 32]);
    let evidence_digest = [0x44; 32];
    let entries = ["denylist/global"];
    let issued_at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut rng = FixedProofTokenRng { byte: 0xA8 };
    let token = ProofToken::mint(
        &mut rng,
        &digest_key,
        &signing,
        &iroha_crypto::sorafs::proof_token::ProofTokenParams {
            moderation: ProofTokenModerationAction::Quarantine,
            entry_ids: &entries,
            evidence_digest: &evidence_digest,
            issued_at,
            expires_at: None,
        },
    )
    .expect("mint proof token");
    let request = TransparencyProofTokenVerifyRequestDto {
        token_b64: token.encode_base64(),
        verifying_key_hex: hex::encode(wrong_signing.verifying_key().to_bytes()),
        evidence_digest_hex: Some(hex::encode([0x45; 32])),
        digest_key_hex: Some(hex::encode([0x22; 32])),
        now_unix: Some(1_700_000_120),
    };

    let app = mk_app_state_for_tests();
    let response = verify_transparency_proof_token(app.clone(), HeaderMap::new(), request).await;
    let value = ok_json(response, "collect invalid proof-token verification body").await;
    assert_eq!(value.get("valid").json_bool(), Some(false));
    assert_eq!(value.get("signature_valid").json_bool(), Some(false));
    assert_eq!(value.get("digest_valid").json_bool(), Some(false));

    let request = TransparencyProofTokenVerifyRequestDto {
        token_b64: token.encode_base64(),
        verifying_key_hex: hex::encode(signing.verifying_key().to_bytes()),
        evidence_digest_hex: None,
        digest_key_hex: Some(hex::encode([0x22; 32])),
        now_unix: Some(1_700_000_120),
    };
    let response = verify_transparency_proof_token(app.clone(), HeaderMap::new(), request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let request = TransparencyProofTokenVerifyRequestDto {
        token_b64: token.encode_base64(),
        verifying_key_hex: hex::encode([0u8; 32]),
        evidence_digest_hex: None,
        digest_key_hex: None,
        now_unix: Some(1_700_000_120),
    };
    let response = verify_transparency_proof_token(app, HeaderMap::new(), request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transparency_proof_token_verify_rejects_noncanonical_verifying_key() {
    const ED25519_NONCANONICAL_IDENTITY: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];

    let mut request = valid_transparency_proof_token_verify_request(0xA9);
    request.verifying_key_hex = hex::encode(ED25519_NONCANONICAL_IDENTITY);

    let app = mk_app_state_for_tests();
    let response = verify_transparency_proof_token(app, HeaderMap::new(), request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body_bytes = collect_body_bytes(
        response.into_body(),
        "collect noncanonical proof-token verification body",
    )
    .await;
    let body_text = String::from_utf8_lossy(&body_bytes);
    assert!(
        body_text.contains("non-canonical ed25519 public key encoding"),
        "unexpected proof-token verification error body: {body_text}"
    );
}

#[tokio::test]
async fn transparency_proof_token_verify_uses_proof_rate_limiter() {
    let mut app = mk_app_state_for_tests();
    {
        let state = Arc::get_mut(&mut app).expect("unique app state");
        state.proof_rate_limiter = crate::limits::RateLimiter::new(Some(1), Some(1));
        state.proof_limits.retry_after = Duration::from_secs(7);
    }

    let first = verify_transparency_proof_token(
        app.clone(),
        HeaderMap::new(),
        valid_transparency_proof_token_verify_request(0xA9),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);

    let second = verify_transparency_proof_token(
        app,
        HeaderMap::new(),
        valid_transparency_proof_token_verify_request(0xAA),
    )
    .await;
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(header_text(second.headers(), RETRY_AFTER), Some("7"));
}

#[tokio::test]
async fn transparency_proof_token_verify_honors_api_token_enforcement() {
    let mut app = mk_app_state_for_tests();
    {
        let state = Arc::get_mut(&mut app).expect("unique app state");
        state.require_api_token = true;
        let mut tokens = HashSet::new();
        tokens.insert("secret".to_string());
        state.api_tokens_set = Arc::new(tokens);
    }

    let denied = verify_transparency_proof_token(
        app.clone(),
        HeaderMap::new(),
        valid_transparency_proof_token_verify_request(0xAB),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let mut headers = HeaderMap::new();
    headers.insert("x-api-token", HeaderValue::from_static("secret"));
    let allowed = verify_transparency_proof_token(
        app,
        headers,
        valid_transparency_proof_token_verify_request(0xAC),
    )
    .await;
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn transparency_proof_token_issuance_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let body = proof_token_issuance_body(transparency_proof_token_issuance_request(0xAD));

    let response = handle_post_sorafs_transparency_token_issuance(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(TRANSPARENCY_PROOF_TOKEN_ISSUANCES_ROUTE),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn transparency_proof_token_issuance_endpoint_publishes_signed_frame() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let request = transparency_proof_token_issuance_request(0xAE);
    let signer_key_hex = request.signer_key_hex.clone();

    let response = post_transparency_proof_token_issuance(
        app.clone(),
        &auth.provider,
        proof_token_issuance_body(request),
    )
    .await;
    let value = accepted_json(response, "collect proof-token issuance ingest body").await;
    assert_json_str_fields(
        &value,
        &[
            (
                "schema",
                "sorafs.transparency.proof_token_issuance.ingest.v1",
            ),
            ("publication_status", "published_to_local_governance_dag"),
            ("signer_key_hex", signer_key_hex.as_str()),
        ],
    );
    assert_eq!(value.get("entry_count").json_u64(), Some(2));
    assert_json_path_str(&value, &["metadata", "feed"], "torii");

    let response = handle_get_sorafs_transparency_token_issuances(
        State(app),
        HeaderMap::new(),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect proof-token issuance readback body").await;
    assert_eq!(value.get("published_token_count").json_u64(), Some(1));
    assert_eq!(value.get("distinct_signer_count").json_u64(), Some(1));
    assert_json_first_path_str(
        &value,
        &["entries", "labels", "signer_key_hex"],
        signer_key_hex.as_str(),
    );
}

#[tokio::test]
async fn transparency_proof_token_issuance_endpoint_rejects_bad_signer() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let mut request = transparency_proof_token_issuance_request(0xAF);
    let wrong_signing = SigningKey::from_bytes(&[0x48; 32]);
    request.signer_key_hex = hex::encode(wrong_signing.verifying_key().to_bytes());

    let response = post_transparency_proof_token_issuance(
        app,
        &auth.provider,
        proof_token_issuance_body(request),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transparency_cycle_api_reads_and_verifies_local_publication() {
    let (app, _temp_dir, cycle_id_hex, entry_id_hex, digest_hex) =
        sorafs_app_state_with_transparency_publication();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Cycles,
        "collect transparency cycles body",
    )
    .await;
    assert_schema(&value, "sorafs.transparency.cycles.v1");
    assert_eq!(value.get("published_cycle_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_cycle_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(50));
    assert_eq!(value.get("truncated").json_bool(), Some(false));
    assert_json_first_path_str(&value, &["cycles", "cycle_id_hex"], cycle_id_hex.as_str());

    let response = handle_get_sorafs_transparency_cycle(
        State(app.clone()),
        HeaderMap::new(),
        Path(format!("hex:{cycle_id_hex}")),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect transparency cycle body").await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.transparency.cycle_publication.v1"),
            ("cycle_id_hex", cycle_id_hex.as_str()),
            ("encoded_blake3", digest_hex.as_str()),
        ],
    );
    assert_json_path_bool(&value, &["verification", "valid"], true);
    assert_json_path_u64(&value, &["verification", "proof_count"], 2);
    assert_eq!(value.get("proof_count").json_u64(), Some(2));
    assert_eq!(value.get("returned_proof_count").json_u64(), Some(2));
    assert_eq!(value.get("limit").json_u64(), Some(50));
    assert_eq!(value.get("truncated_proofs").json_bool(), Some(false));

    let response = handle_get_sorafs_transparency_cycle(
        State(app.clone()),
        HeaderMap::new(),
        Path(cycle_id_hex.clone()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect bounded transparency cycle body").await;
    assert_eq!(value.get("proof_count").json_u64(), Some(2));
    assert_eq!(value.get("returned_proof_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated_proofs").json_bool(), Some(true));
    let proofs = json_path(&value, &["publication", "proofs"])
        .json_array()
        .expect("bounded publication proofs");
    assert_eq!(proofs.len(), 1);
    assert_json_path_u64(&value, &["verification", "proof_count"], 2);

    let response = handle_get_sorafs_transparency_cycle_entry(
        State(app.clone()),
        HeaderMap::new(),
        Path((cycle_id_hex.clone(), entry_id_hex.clone())),
    )
    .await;
    let value = ok_json(response, "collect transparency entry proof body").await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.transparency.entry_proof.v1"),
            ("entry_id_hex", entry_id_hex.as_str()),
        ],
    );
    assert!(value.get("proof").is_some());
    assert_json_path_bool(&value, &["verification", "all_proofs_verified"], true);
}

#[tokio::test]
async fn transparency_cycle_api_rejects_bad_ids_missing_entries_and_path_escape() {
    let (app, temp_dir, cycle_id_hex, _entry_id_hex, _digest_hex) =
        sorafs_app_state_with_transparency_publication();

    let response = handle_get_sorafs_transparency_cycle(
        State(app.clone()),
        HeaderMap::new(),
        Path("abcd".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_transparency_cycle_entry(
        State(app.clone()),
        HeaderMap::new(),
        Path((cycle_id_hex.clone(), "ff".repeat(16))),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let (index_path, mut index) = read_governance_publish_index(&temp_dir);
    let governance_dir = index_path.parent().expect("governance directory");
    let response = handle_get_sorafs_transparency_cycles(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(None),
    )
    .await;
    let etag = response
        .headers()
        .get(ETAG)
        .cloned()
        .expect("transparency cycle etag");
    let encoded_path = json_first_path(&index, &["entries", "encoded_path"])
        .json_str()
        .expect("encoded path")
        .to_owned();
    fs::write(governance_dir.join(encoded_path), b"tampered transparency")
        .expect("tamper encoded publication");
    let mut headers = HeaderMap::new();
    headers.insert(IF_NONE_MATCH, etag);
    let response = handle_get_sorafs_transparency_cycle(
        State(app.clone()),
        headers,
        Path(cycle_id_hex.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let entries = index
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .expect("entries");
    let entry = entries[0].as_object_mut().expect("entry object");
    entry.insert("encoded_path".into(), Value::from("../escape.to"));
    write_json_fixture(&index_path, &index, "escaped publish index");

    let response = handle_get_sorafs_transparency_cycle(
        State(app),
        HeaderMap::new(),
        Path(cycle_id_hex),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn transparency_proof_token_issuance_index_reads_local_publish_index() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Tokens,
        "collect proof-token issuance dashboard body",
    )
    .await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.transparency.proof_token_issuances.v1"),
            ("payload_kind", PROOF_TOKEN_ISSUANCE_KIND),
        ],
    );
    assert_eq!(value.get("published_token_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_token_count").json_u64(), Some(1));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated").json_bool(), Some(false));
    assert_eq!(value.get("distinct_token_count").json_u64(), Some(1));
    assert_eq!(value.get("distinct_signer_count").json_u64(), Some(1));
    assert_eq!(value.get("bound_entry_count_total").json_u64(), Some(2));
    assert_eq!(value.get("expiring_token_count").json_u64(), Some(1));
    assert_eq!(value.get("evidence_digest_count").json_u64(), Some(1));
    assert_json_path_u64(&value, &["action_code_counts", "2"], 1);
    assert_json_first_path_str(
        &value,
        &["entries", "payload_kind"],
        PROOF_TOKEN_ISSUANCE_KIND,
    );
}

#[tokio::test]
async fn transparency_readback_limit_query_bounds_response_arrays() {
    let (app, temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();
    let (index_path, mut index) = read_governance_publish_index(&temp_dir);
    {
        let entries = index
            .get_mut("entries")
            .and_then(Value::as_array_mut)
            .expect("entries array");
        let mut duplicate = entries[5].clone();
        let duplicate = duplicate.as_object_mut().expect("duplicate entry object");
        duplicate.insert("position".into(), Value::from(6_u64));
        duplicate.insert("published_at_unix".into(), Value::from(1_800_000_306_u64));
        let labels = duplicate
            .get_mut("labels")
            .and_then(Value::as_object_mut)
            .expect("proof-token labels");
        labels.insert("token_id_hex".into(), Value::from("71".repeat(16)));
        labels.insert("signer_key_hex".into(), Value::from("72".repeat(32)));
        entries.push(Value::Object(duplicate.clone()));
    }
    let index_object = index.as_object_mut().expect("index object");
    index_object.insert("entry_count".into(), Value::from(7_u64));
    index_object
        .get_mut("payload_kind_counts")
        .and_then(Value::as_object_mut)
        .expect("payload kind counts")
        .insert(PROOF_TOKEN_ISSUANCE_KIND.into(), Value::from(2_u64));
    index_object
        .get_mut("by_payload_kind")
        .and_then(Value::as_object_mut)
        .and_then(|lookup| lookup.get_mut(PROOF_TOKEN_ISSUANCE_KIND))
        .and_then(Value::as_array_mut)
        .expect("proof-token lookup")
        .push(Value::from(6_u64));
    write_json_fixture(&index_path, &index, "publish index");

    let response = handle_get_sorafs_transparency_token_issuances(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "limited transparency token issuances").await;
    assert_single_entry_page(&value, "published_token_count", "returned_token_count");
    assert_eq!(value.get("distinct_token_count").json_u64(), Some(2));

    let response = handle_get_sorafs_transparency_explorer(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect limited explorer body").await;
    assert_eq!(value.get("proof_token_issuance_count").json_u64(), Some(2));
    assert_value_u64(&value, "returned_proof_token_issuance_count", 1);
    assert_value_bool(&value, "truncated_proof_token_issuances", true);

    let response = handle_get_sorafs_transparency_token_issuances(
        State(app),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=bad".to_owned())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transparency_explorer_ui_serves_static_browser_shell() {
    let response = handle_get_sorafs_transparency_explorer_ui().await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("text/html; charset=utf-8"))
    );
    assert_eq!(
        response
            .headers()
            .get(HeaderName::from_static("x-content-type-options")),
        Some(&HeaderValue::from_static("nosniff"))
    );
    assert_eq!(
        response.headers().get(CACHE_CONTROL),
        Some(&HeaderValue::from_static("no-store"))
    );
    let body_bytes = collect_body_bytes(
        response.into_body(),
        "collect transparency explorer UI body",
    )
    .await;
    let body = String::from_utf8(body_bytes.to_vec()).expect("HTML body is UTF-8");
    assert!(body.contains("SoraFS Transparency Explorer"));
    assert!(body.contains("/v1/sorafs/transparency/explorer"));
    assert!(body.contains("proof_token_issuances"));
    assert!(!body.contains("payload_b64"));
}

#[tokio::test]
async fn transparency_explorer_snapshot_reads_proof_token_publish_index() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Explorer,
        "collect explorer snapshot body",
    )
    .await;
    assert_schema(&value, "sorafs.transparency.explorer_snapshot.v1");
    assert_json_u64_fields(
        &value,
        &[
            ("published_cycle_count", 0),
            ("returned_cycle_count", 0),
            ("proof_token_issuance_count", 1),
            ("returned_proof_token_issuance_count", 1),
            ("limit", DEFAULT_LIST_LIMIT as u64),
        ],
    );
    assert_eq!(value.get("truncated_cycles").json_bool(), Some(false));
    assert_value_bool(&value, "truncated_proof_token_issuances", false);
    assert_json_path_u64(
        &value,
        &["payload_kind_counts", PROOF_TOKEN_ISSUANCE_KIND],
        1,
    );
    assert_json_path_u64(&value, &["proof_token_summary", "distinct_token_count"], 1);
    assert_json_first_path_str(
        &value,
        &["proof_token_issuances", "payload_kind"],
        PROOF_TOKEN_ISSUANCE_KIND,
    );
}

#[tokio::test]
async fn transparency_explorer_snapshot_reads_cycle_summaries() {
    let (app, _temp_dir, cycle_id_hex, _entry_id_hex, _digest_hex) =
        sorafs_app_state_with_transparency_publication();

    let response = handle_get_sorafs_transparency_explorer(
        State(app),
        HeaderMap::new(),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect explorer cycle snapshot body").await;
    assert_eq!(value.get("published_cycle_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_cycle_count").json_u64(), Some(1));
    assert_json_first_path_str(&value, &["cycles", "cycle_id_hex"], cycle_id_hex.as_str());
    assert_json_path_u64(&value, &["proof_token_summary", "distinct_token_count"], 0);
}

#[tokio::test]
async fn appeal_finance_reports_dashboard_reads_local_publish_index() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Reports,
        "collect appeal finance report dashboard body",
    )
    .await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.appeal_finance.reports.v1"),
            ("payload_kind", APPEAL_FINANCE_REPORT_KIND),
        ],
    );
    assert_eq!(value.get("published_report_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_report_count").json_u64(), Some(1));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated").json_bool(), Some(false));
    assert_eq!(value.get("distinct_case_count").json_u64(), Some(1));
    assert_eq!(value.get("total_deposit_xor").json_str(), Some("420"));
    assert_eq!(value.get("total_refund_xor").json_str(), Some("420"));
    assert_eq!(value.get("total_treasury_xor").json_str(), Some("25"));
    assert_eq!(value.get("total_held_xor").json_str(), Some("0"));
    assert_eq!(value.get("total_panel_reward_xor").json_str(), Some("85"));
    assert_eq!(value.get("total_rewards_paid_xor").json_str(), Some("60"));
    assert_value_str(&value, "total_rewards_forfeited_treasury_xor", "25");
    assert_json_path_u64(
        &value,
        &["outcomes", "overturn", "published_report_count"],
        1,
    );
    assert_json_path_str(&value, &["outcomes", "overturn", "treasury_xor"], "25");
    assert_json_first_path_str(
        &value,
        &["entries", "payload_kind"],
        APPEAL_FINANCE_REPORT_KIND,
    );
}

#[tokio::test]
async fn appeal_finance_weekly_rollups_dashboard_reads_local_publish_index() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Rollups,
        "collect weekly rollup dashboard body",
    )
    .await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.appeal_finance.weekly_rollups.v1"),
            ("payload_kind", APPEAL_FINANCE_WEEKLY_ROLLUP_KIND),
        ],
    );
    assert_eq!(value.get("published_rollup_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_rollup_count").json_u64(), Some(1));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated").json_bool(), Some(false));
    assert_eq!(value.get("source_report_count_total").json_u64(), Some(3));
    assert_eq!(value.get("reported_case_count_total").json_u64(), Some(2));
    assert_eq!(value.get("juror_payout_count_total").json_u64(), Some(7));
    assert_json_path_u64(&value, &["cycles", "2026-W26", "published_rollup_count"], 1);
    assert_json_first_path_str(
        &value,
        &["entries", "payload_kind"],
        APPEAL_FINANCE_WEEKLY_ROLLUP_KIND,
    );
}

#[tokio::test]
async fn appeal_finance_settlement_receipts_dashboard_reads_local_publish_index() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let (value, _) = governance_cached_json(
        &app,
        CachedRoute::Receipts,
        "collect settlement receipt dashboard body",
    )
    .await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.appeal_finance.settlement_receipts.v1"),
            ("payload_kind", APPEAL_FINANCE_SETTLEMENT_RECEIPT_KIND),
        ],
    );
    assert_eq!(value.get("published_receipt_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_receipt_count").json_u64(), Some(1));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated").json_bool(), Some(false));
    assert_eq!(value.get("distinct_case_count").json_u64(), Some(1));
    assert_eq!(value.get("total_step_amount_xor").json_str(), Some("420"));
    assert_eq!(value.get("total_treasury_xor").json_str(), Some("210"));
    assert_eq!(value.get("total_held_xor").json_str(), Some("210"));
    assert_json_path_u64(
        &value,
        &["steps", "drawdown_non_refund", "published_receipt_count"],
        1,
    );
    assert_json_path_u64(
        &value,
        &["reconciliation_statuses", "pending_forwarder_submission"],
        1,
    );
    assert_json_first_path_str(
        &value,
        &["entries", "payload_kind"],
        APPEAL_FINANCE_SETTLEMENT_RECEIPT_KIND,
    );
    let expected_policy_digest_hex = "44".repeat(32);
    assert_json_first_path_str(
        &value,
        &["entries", "labels", "appeal_finance_policy_digest_hex"],
        expected_policy_digest_hex.as_str(),
    );
}

#[tokio::test]
async fn appeal_finance_dashboards_limit_query_bounds_response_arrays() {
    let (app, temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();
    let (index_path, mut index) = read_governance_publish_index(&temp_dir);
    {
        let entries = index
            .get_mut("entries")
            .and_then(Value::as_array_mut)
            .expect("entries array");
        for (source_position, duplicate_position, published_at_unix) in [
            (2_usize, 6_u64, 1_800_000_306_u64),
            (3_usize, 7_u64, 1_800_000_307_u64),
            (4_usize, 8_u64, 1_800_000_308_u64),
        ] {
            let mut duplicate = entries[source_position].clone();
            let duplicate_object = duplicate.as_object_mut().expect("duplicate entry object");
            duplicate_object.insert("position".into(), Value::from(duplicate_position));
            duplicate_object.insert("published_at_unix".into(), Value::from(published_at_unix));
            entries.push(duplicate);
        }
    }
    let index_object = index.as_object_mut().expect("index object");
    index_object.insert("entry_count".into(), Value::from(9_u64));
    let payload_counts = index_object
        .get_mut("payload_kind_counts")
        .and_then(Value::as_object_mut)
        .expect("payload kind counts");
    payload_counts.insert(APPEAL_FINANCE_REPORT_KIND.into(), Value::from(2_u64));
    payload_counts.insert(APPEAL_FINANCE_WEEKLY_ROLLUP_KIND.into(), Value::from(2_u64));
    payload_counts.insert(
        APPEAL_FINANCE_SETTLEMENT_RECEIPT_KIND.into(),
        Value::from(2_u64),
    );
    let by_payload_kind = index_object
        .get_mut("by_payload_kind")
        .and_then(Value::as_object_mut)
        .expect("by_payload_kind lookup");
    by_payload_kind
        .get_mut(APPEAL_FINANCE_REPORT_KIND)
        .and_then(Value::as_array_mut)
        .expect("report lookup")
        .push(Value::from(6_u64));
    by_payload_kind
        .get_mut(APPEAL_FINANCE_WEEKLY_ROLLUP_KIND)
        .and_then(Value::as_array_mut)
        .expect("rollup lookup")
        .push(Value::from(7_u64));
    by_payload_kind
        .get_mut(APPEAL_FINANCE_SETTLEMENT_RECEIPT_KIND)
        .and_then(Value::as_array_mut)
        .expect("settlement receipt lookup")
        .push(Value::from(8_u64));
    write_json_fixture(&index_path, &index, "publish index");

    let response = handle_get_sorafs_appeal_finance_reports(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "limited appeal-finance reports").await;
    assert_single_entry_page(&value, "published_report_count", "returned_report_count");

    let response = handle_get_sorafs_appeal_finance_weekly_rollups(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "limited appeal-finance weekly rollups").await;
    assert_single_entry_page(&value, "published_rollup_count", "returned_rollup_count");

    let response = handle_get_sorafs_appeal_finance_settlement_receipts(
        State(app),
        HeaderMap::new(),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "limited appeal-finance settlement receipts").await;
    assert_single_entry_page(&value, "published_receipt_count", "returned_receipt_count");
}

#[tokio::test]
async fn governance_dag_publish_index_rejects_bad_and_missing_lookups() {
    let (app, _temp_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();

    let response = handle_get_sorafs_governance_dag_publish_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path("abcd".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_publish_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("bad kind".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_publish_digest(
        State(app),
        HeaderMap::new(),
        Path("99".repeat(32)),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn governance_dag_lookup_limit_query_bounds_matching_arrays() {
    let (publish_app, publish_dir, _digest_hex) = sorafs_app_state_with_governance_publish_index();
    let (publish_path, mut publish_index) = read_governance_publish_index(&publish_dir);
    let publish_map = publish_index
        .as_object_mut()
        .expect("publish index object fixture");
    let entries = publish_map
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .expect("publish entries");
    let mut duplicate = entries.first().cloned().expect("repair audit entry");
    if let Value::Object(entry) = &mut duplicate {
        entry.insert("position".into(), Value::from(6_u64));
        entry.insert("encoded_blake3".into(), Value::from("77".repeat(32)));
    }
    entries.push(duplicate);
    publish_map.insert("entry_count".into(), Value::from(7_u64));
    publish_map
        .get_mut("payload_kind_counts")
        .and_then(Value::as_object_mut)
        .expect("payload kind counts")
        .insert("repair_audit".into(), Value::from(2_u64));
    publish_map
        .get_mut("by_payload_kind")
        .and_then(Value::as_object_mut)
        .expect("publish by payload kind")
        .insert(
            "repair_audit".into(),
            Value::Array(vec![Value::from(0_u64), Value::from(6_u64)]),
        );
    write_json_fixture(&publish_path, &publish_index, "publish index fixture");

    let response = handle_get_sorafs_governance_dag_publish_kind(
        State(publish_app),
        HeaderMap::new(),
        Path("repair_audit".to_owned()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect publish lookup body").await;
    assert_governance_lookup_page(&value, "entries");

    let (car_app, car_dir, _digest_hex, _car_archive_hex) =
        sorafs_app_state_with_governance_car_queue();
    let car_path = car_dir
        .path()
        .join("governance")
        .join(GOVERNANCE_DAG_CAR_QUEUE_FILE);
    let mut car_queue: Value =
        norito::json::from_slice(&fs::read(&car_path).expect("read CAR queue fixture"))
            .expect("decode CAR queue fixture");
    let car_map = car_queue.as_object_mut().expect("CAR queue object fixture");
    let segments = car_map
        .get_mut("segments")
        .and_then(Value::as_array_mut)
        .expect("CAR queue segments");
    let mut duplicate = segments.first().cloned().expect("repair segment");
    if let Value::Object(segment) = &mut duplicate {
        segment.insert("queue_position".into(), Value::from(2_u64));
        segment.insert("encoded_blake3".into(), Value::from("78".repeat(32)));
    }
    segments.push(duplicate);
    car_map.insert("segment_count".into(), Value::from(3_u64));
    car_map.insert("assembled_count".into(), Value::from(3_u64));
    car_map
        .get_mut("by_payload_kind")
        .and_then(Value::as_object_mut)
        .expect("CAR queue by payload kind")
        .insert(
            "repair_audit".into(),
            Value::Array(vec![Value::from(0_u64), Value::from(2_u64)]),
        );
    write_json_fixture(&car_path, &car_queue, "CAR queue fixture");

    let response = handle_get_sorafs_governance_dag_car_queue_kind(
        State(car_app),
        HeaderMap::new(),
        Path("repair_audit".to_owned()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect CAR queue lookup body").await;
    assert_governance_lookup_page(&value, "segments");

    let (runtime_app, runtime_dir, _digest_hex, _block_cid_hex, _node_cid_hex) =
        sorafs_app_state_with_governance_runtime_index();
    let runtime_path = runtime_dir
        .path()
        .join("governance")
        .join(GOVERNANCE_DAG_RUNTIME_INDEX_FILE);
    let mut runtime_index: Value =
        norito::json::from_slice(&fs::read(&runtime_path).expect("read runtime index fixture"))
            .expect("decode runtime index fixture");
    let runtime_map = runtime_index
        .as_object_mut()
        .expect("runtime index object fixture");
    let blocks = runtime_map
        .get_mut("blocks")
        .and_then(Value::as_array_mut)
        .expect("runtime blocks");
    let mut duplicate = blocks.first().cloned().expect("deal settlement block");
    if let Value::Object(block) = &mut duplicate {
        block.insert("position".into(), Value::from(2_u64));
        block.insert("sequence".into(), Value::from(2_u64));
        block.insert("encoded_blake3".into(), Value::from("79".repeat(32)));
        block.insert("block_cid_hex".into(), Value::from("7a".repeat(32)));
        block.insert("node_cid_hex".into(), Value::from("7b".repeat(32)));
    }
    blocks.push(duplicate);
    runtime_map.insert("block_count".into(), Value::from(3_u64));
    runtime_map
        .get_mut("by_payload_kind")
        .and_then(Value::as_object_mut)
        .expect("runtime by payload kind")
        .insert(
            "deal_settlement".into(),
            Value::Array(vec![Value::from(0_u64), Value::from(2_u64)]),
        );
    write_json_fixture(&runtime_path, &runtime_index, "runtime index fixture");

    let response = handle_get_sorafs_governance_dag_runtime_kind(
        State(runtime_app),
        HeaderMap::new(),
        Path("deal_settlement".to_owned()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect runtime lookup body").await;
    assert_governance_lookup_page(&value, "blocks");
}

#[tokio::test]
async fn governance_dag_car_queue_and_lookups_read_local_queue() {
    let (app, _temp_dir, digest_hex, car_archive_hex) =
        sorafs_app_state_with_governance_car_queue();

    let (value, _) =
        governance_cached_json(&app, CachedRoute::CarQueue, "collect CAR queue body").await;
    assert_schema(&value, "sorafs.governance_dag.car_queue.v1");
    assert_eq!(value.get("segment_count").json_u64(), Some(2));
    assert_eq!(value.get("assembled_count").json_u64(), Some(2));
    assert_eq!(value.get("pending_count").json_u64(), Some(0));

    let response = handle_get_sorafs_governance_dag_car_queue_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path(format!("hex:{digest_hex}")),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect digest lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.car_queue.digest.lookup.v1");
    assert_eq!(value.get("count").json_u64(), Some(1));
    assert_json_first_path_str(&value, &["segments", "payload_kind"], "repair_audit");

    let response = handle_get_sorafs_governance_dag_car_queue_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("repair_audit".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect kind lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.car_queue.kind.lookup.v1");
    assert_json_first_path_str(&value, &["segments", "encoded_blake3"], digest_hex.as_str());

    let response = handle_get_sorafs_governance_dag_car_queue_archive(
        State(app.clone()),
        HeaderMap::new(),
        Path(car_archive_hex.clone()),
    )
    .await;
    let value = ok_json(response, "collect archive lookup body").await;
    assert_schema(&value, "sorafs.governance_dag.car_queue.archive.lookup.v1");
    assert_json_path_str(
        &value,
        &["segment", "car_archive_blake3"],
        car_archive_hex.as_str(),
    );
}

#[tokio::test]
async fn governance_dag_car_queue_rejects_bad_and_missing_lookups() {
    let (app, _temp_dir, _digest_hex, _car_archive_hex) =
        sorafs_app_state_with_governance_car_queue();

    let response = handle_get_sorafs_governance_dag_car_queue_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path("abcd".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_car_queue_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("bad kind".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_car_queue_archive(
        State(app.clone()),
        HeaderMap::new(),
        Path("abcd".to_string()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_car_queue_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path("ff".repeat(32)),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = handle_get_sorafs_governance_dag_car_queue_archive(
        State(app),
        HeaderMap::new(),
        Path("ee".repeat(32)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
