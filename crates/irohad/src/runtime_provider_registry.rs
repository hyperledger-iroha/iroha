//! Deployment-owned runtime-provider registry boundary for the standard daemon launcher.
//!
//! This module deliberately projects only public provider bindings out of
//! [`iroha_config`]. The deployment registry never receives the full node
//! configuration, because that structure also contains validator keys, API
//! tokens, and other values that runtime-provider discovery must not observe.

use std::fmt;

use iroha_config::parameters::{
    actual::Root as Config,
    defaults::sorafs::storage::provider_ingest_runtime::outbox as provider_ingest_outbox_defaults,
    is_production_runtime_handle,
};
use rand::{rand_core::TryRngCore as _, rngs::OsRng};

use crate::IrohaRuntimeDeps;

mod binding_collection;
mod dependency_scope;
mod stream_token_gateway;
mod stream_token_signer;

use binding_collection::{
    append_required_governance_request_auth_binding, append_required_governance_service_binding,
    collect_configured_bindings,
};
use dependency_scope::{dependency_is_present, has_unrequested_dependency};

const MAX_PROVIDER_INGEST_SOURCE_STREAMS_V1: u32 = 1_024;
const GOVERNANCE_DAG_SIGNER_STARTUP_CHALLENGE_DOMAIN_V1: &[u8] =
    b"sorafs.governance-dag.registry-startup-possession.v1\0";

/// One runtime-provider role understood by the V1 daemon launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
#[non_exhaustive]
pub enum IrohaRuntimeProviderSlotV1 {
    /// Moderation quarantine-object data-key wrapper.
    ModerationQuarantineKeyWrapper = 1,
    /// Threshold-PRF provider used by transparency publication.
    PrivacyCyclePrfProvider = 2,
    /// Finalized release-anchor provider used by transparency publication.
    PrivacyReleaseAnchor = 3,
    /// External sealed-CAS leader lease used by transparency publication.
    TransparencyLeaderLease = 4,
    /// Fused privacy Governance target writer.
    FencedPrivacyPublisher = 5,
    /// Authenticated authoritative-head reader paired with the fused writer.
    FencedPrivacyHeadReader = 6,
    /// HSM/KMS signer used by the embedded Governance DAG publisher.
    GovernanceDagSigner = 7,
    /// Authenticator used for Governance DAG Kubo/IPFS/IPNS requests.
    GovernanceDagIpfsAuthenticator = 8,
    /// Authenticator used for signed Governance DAG head compare-and-swap.
    GovernanceDagHeadAuthenticator = 9,
    /// Sealed monotonic Governance DAG service and local-producer state store.
    GovernanceDagCheckpointStore = 10,
    /// HSM/KMS signer used for `SoraFS` stream-token issuance.
    StreamTokenSigner = 11,
    /// One appeal-finance transaction signer.
    AppealFinanceTransactionSigner = 12,
    /// Appeal-finance sealed checkpoint provider.
    AppealFinanceCheckpoint = 13,
    /// Native proof-outcome transaction signer.
    ProofOutcomeTransactionSigner = 14,
    /// Native repair transaction signer.
    RepairTransactionSigner = 15,
    /// Native reserve/rent transaction signer.
    ReserveTransactionSigner = 16,
    /// Native orderbook transaction signer.
    OrderbookTransactionSigner = 17,
    /// Moderation native-transaction signer.
    ModerationTransactionSigner = 18,
    /// Moderation settlement durable handoff.
    ModerationSettlementHandoff = 19,
    /// Moderation publication durable handoff.
    ModerationPublicationHandoff = 20,
    /// Moderation panel-notification delivery boundary.
    ModerationPanelNotification = 21,
    /// Evidence-viewer `WebAuthn` boundary.
    EvidenceViewerWebAuthn = 22,
    /// Evidence-viewer finalized grant authority.
    EvidenceViewerGrantAuthority = 23,
    /// Evidence-viewer receipt signer.
    EvidenceViewerReceiptSigner = 24,
    /// Evidence-viewer erasure boundary.
    EvidenceViewerErasure = 25,
    /// Evidence-viewer authoritative checkpoint store.
    EvidenceViewerCheckpointStore = 26,
    /// `PoP` credential provider registry.
    PopCredentialProviderRegistry = 27,
    /// Independently administered `PoTR` gateway signer.
    PotrGatewaySigner = 28,
    /// Independently administered `PoTR` provider signer.
    PotrProviderSigner = 29,
    /// Gateway ACME client.
    GatewayAcmeClient = 30,
    /// Gateway authenticated compliance-feed transport.
    GatewayComplianceFeedTransport = 31,
    /// Reputation native journal-transaction submitter.
    ReputationJournalTransactionSubmitter = 32,
    /// Reputation external threshold signer.
    ReputationThresholdSigner = 33,
    /// Reputation Governance DAG publication/readback provider.
    ReputationGovernanceDag = 34,
    /// Billing immutable finalized-query provider.
    BillingFinalizedQuery = 35,
    /// Billing consensus journal verifier.
    BillingJournalVerifier = 36,
    /// Billing statement HSM/KMS signer.
    BillingStatementSigner = 37,
    /// Billing immutable statement publisher.
    BillingStatementPublisher = 38,
    /// Billing acknowledgement authority.
    BillingAcknowledgementAuthority = 39,
    /// Billing sealed epoch-witness store.
    BillingEpochWitnessStore = 40,
    /// Provider-ingest authenticated source transport.
    ProviderIngestAuthenticatedSource = 41,
    /// Provider-ingest governed completion-signer resolver.
    ProviderIngestCompletionSignerResolver = 42,
    /// Provider-ingest completion signer resolved by the governed resolver.
    ProviderIngestCompletionSigner = 43,
    /// Provider-ingest sealed monotonic checkpoint store.
    ProviderIngestCheckpointStore = 44,
    /// Provider-ingest finalized-archive retention approval authority.
    ProviderIngestRetentionAuthority = 45,
    /// Authenticated immutable finalized-PoR replay archive.
    PorFinalizedReplayArchive = 46,
    /// Authenticated immutable evidence-viewer compaction archive.
    EvidenceViewerCompactionArchive = 47,
    /// Reputation finalized-archive sealed retention approval authority.
    ReputationFinalizedArchiveRetentionAuthority = 48,
    /// Soracloud runtime mutation and purpose-separated provenance signer.
    SoracloudRuntimeMutationSigner = 49,
    /// Reputation journal externally sealed monotonic checkpoint provider.
    ReputationJournalCheckpoint = 50,
    /// Authenticated Hugging Face inference credential provider.
    SoracloudHfInferenceCredentialProvider = 51,
    /// Moderation sealed predecessor-bound monotonic checkpoint store.
    ModerationCheckpointStore = 52,
    /// Evidence-viewer signed monotonic transparency-head publisher.
    EvidenceViewerTransparencyPublisher = 53,
    /// Stream-token quota, sealed-sequence, and ordered callback-outbox owner.
    StreamTokenGatewayAdmission = 54,
}

impl IrohaRuntimeProviderSlotV1 {
    /// Return the stable first-release broker protocol identifier for this role.
    #[must_use]
    pub const fn wire_id(self) -> u16 {
        self as u16
    }
}

/// Public identity and optional exact qualification of one requested provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrohaRuntimeProviderBindingV1 {
    slot: IrohaRuntimeProviderSlotV1,
    handle: String,
    revision: Option<u64>,
    policy_digest: Option<[u8; 32]>,
    stream_token_signer_public_key: Option<[u8; 32]>,
    stream_token_gateway_admission_qualification:
        Option<iroha_torii::sorafs::StreamTokenGatewayAdmissionQualificationV1>,
    stream_token_gateway_admission_max_pending: Option<u32>,
    stream_token_gateway_admission_max_tracked_tokens: Option<u32>,
    stream_token_gateway_admission_reconcile_max_items: Option<u32>,
    appeal_finance_signer_binding:
        Option<iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding>,
    appeal_finance_checkpoint_binding:
        Option<iroha_config::parameters::actual::SorafsAppealFinanceCheckpointBinding>,
    appeal_finance_checkpoint_max_bytes: Option<u64>,
    pop_credential_runtime_binding: Option<PopCredentialRuntimeBindingV1>,
    potr_runtime_binding: Option<iroha_config::parameters::actual::SorafsPotrRuntimeBinding>,
    native_signer_binding: Option<iroha_torii::SorafsNativeTransactionSignerBindingV1>,
    soracloud_runtime_signer_binding:
        Option<crate::soracloud_runtime_signer::SoracloudRuntimeSignerBindingV1>,
    provider_ingest_signer_binding: Option<sorafs_node::ProviderIngestCompletionSignerBindingV1>,
    provider_ingest_source_limits: Option<ProviderIngestSourceLimitsV1>,
    provider_ingest_checkpoint_max_bytes: Option<u64>,
    provider_ingest_max_signed_transaction_bytes: Option<u64>,
    por_replay_archive_binding: Option<sorafs_node::PorFinalizedReplayArchiveBindingV1>,
    por_replay_archive_proof_limits: Option<PorReplayArchiveProofLimitsV1>,
    evidence_viewer_webauthn_binding: Option<EvidenceViewerWebAuthnBindingV1>,
    evidence_viewer_grant_ttl_ms: Option<u64>,
    evidence_viewer_receipt_signer_public_key: Option<[u8; 32]>,
    evidence_viewer_transparency_publisher_public_key: Option<[u8; 32]>,
    evidence_viewer_checkpoint_max_bytes: Option<u64>,
    moderation_checkpoint_max_bytes: Option<u64>,
    evidence_viewer_archive_id: Option<[u8; 32]>,
    evidence_viewer_archive_public_key: Option<[u8; 32]>,
    evidence_viewer_archive_max_bytes: Option<u64>,
    governance_dag_publisher_peer_id: Option<Vec<u8>>,
    governance_dag_publisher_public_key: Option<[u8; 32]>,
    governance_request_auth_public_key: Option<[u8; 32]>,
    governance_request_auth_max_body_bytes: Option<u64>,
}

/// Public resource limits for the authenticated provider-ingest source broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProviderIngestSourceLimitsV1 {
    /// Exact configured deadline for one source operation.
    pub operation_timeout_ms: u64,
    /// Maximum finalized payload length admitted by local storage.
    pub max_content_bytes: u64,
    /// Maximum governed source identities accepted in one fetch.
    pub max_source_providers: u32,
    /// Maximum independently streamed source fetches.
    pub max_concurrent_streams: u32,
}

/// Public allocation bounds for authenticated finalized-PoR archive proofs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PorReplayArchiveProofLimitsV1 {
    /// Maximum signed successor receipts admitted before inner decoding.
    pub max_successor_receipts: u32,
    /// Maximum canonical bytes admitted for the successor-receipt proof.
    pub max_successor_proof_bytes: u64,
}

/// Exact public WebAuthn policy carried to the local runtime-provider broker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EvidenceViewerWebAuthnBindingV1 {
    /// Canonical relying-party identifier.
    pub rp_id: String,
    /// Exact ordered canonical HTTPS origins accepted by the service.
    pub allowed_origins: Vec<String>,
    /// Maximum lifetime admitted for one issued challenge.
    pub challenge_ttl_ms: u64,
}

/// Exact public inputs accepted by the deployment-owned PoP provider registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PopCredentialRuntimeBindingV1 {
    /// Exact active finalized issuer-policy digest.
    pub issuer_policy_digest: [u8; 32],
    /// Exact governed issuer identity.
    pub issuer_id: String,
    /// Exact non-secret issuer HSM key handle.
    pub issuer_hsm_key_id: String,
    /// Exact governed issuer verification key.
    pub issuer_public_key: [u8; 32],
    /// Exact non-secret encrypted-enrollment recipient handle.
    pub enrollment_recipient_key_id: String,
    /// Exact digest of the hybrid enrollment-recipient public key.
    pub enrollment_recipient_public_key_digest: [u8; 32],
    /// Exact non-secret wallet wrapping-key handle.
    pub wallet_wrapping_key_id: String,
}

impl IrohaRuntimeProviderBindingV1 {
    fn try_new(
        slot: IrohaRuntimeProviderSlotV1,
        handle: impl Into<String>,
        revision: Option<u64>,
        policy_digest: Option<[u8; 32]>,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let handle = handle.into();
        if !is_production_runtime_handle(&handle) {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        match (revision, policy_digest) {
            (Some(0), _) | (Some(_), None) | (None, Some(_)) => {
                return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
            }
            (_, Some(digest)) if digest == [0; 32] => {
                return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
            }
            (Some(_), Some(_)) | (None, None) => {}
        }
        Ok(Self {
            slot,
            handle,
            revision,
            policy_digest,
            stream_token_signer_public_key: None,
            stream_token_gateway_admission_qualification: None,
            stream_token_gateway_admission_max_pending: None,
            stream_token_gateway_admission_max_tracked_tokens: None,
            stream_token_gateway_admission_reconcile_max_items: None,
            appeal_finance_signer_binding: None,
            appeal_finance_checkpoint_binding: None,
            appeal_finance_checkpoint_max_bytes: None,
            pop_credential_runtime_binding: None,
            potr_runtime_binding: None,
            native_signer_binding: None,
            soracloud_runtime_signer_binding: None,
            provider_ingest_signer_binding: None,
            provider_ingest_source_limits: None,
            provider_ingest_checkpoint_max_bytes: None,
            provider_ingest_max_signed_transaction_bytes: None,
            por_replay_archive_binding: None,
            por_replay_archive_proof_limits: None,
            evidence_viewer_webauthn_binding: None,
            evidence_viewer_grant_ttl_ms: None,
            evidence_viewer_receipt_signer_public_key: None,
            evidence_viewer_transparency_publisher_public_key: None,
            evidence_viewer_checkpoint_max_bytes: None,
            moderation_checkpoint_max_bytes: None,
            evidence_viewer_archive_id: None,
            evidence_viewer_archive_public_key: None,
            evidence_viewer_archive_max_bytes: None,
            governance_dag_publisher_peer_id: None,
            governance_dag_publisher_public_key: None,
            governance_request_auth_public_key: None,
            governance_request_auth_max_body_bytes: None,
        })
    }

    fn try_new_governance_dag_signer(
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        publisher_peer_id: &str,
        publisher_public_key_hex: &str,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::GovernanceDagSigner;
        if publisher_peer_id.is_empty()
            || publisher_peer_id.len()
                > sorafs_manifest::GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1
            || !publisher_peer_id
                .bytes()
                .all(|byte| byte.is_ascii_graphic())
            || publisher_public_key_hex.len() != 64
            || !publisher_public_key_hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let public_key = iroha_crypto::PublicKey::from_hex(
            iroha_crypto::Algorithm::Ed25519,
            publisher_public_key_hex,
        )
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let (algorithm, public_key_bytes) = public_key.to_bytes();
        let public_key_bytes: [u8; 32] = public_key_bytes
            .try_into()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if algorithm != iroha_crypto::Algorithm::Ed25519
            || iroha_crypto::ed25519_parse_public_key(&public_key_bytes).is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }

        let mut projected = Self::try_new(slot, handle, Some(revision), Some(policy_digest))?;
        projected.governance_dag_publisher_peer_id = Some(publisher_peer_id.as_bytes().to_vec());
        projected.governance_dag_publisher_public_key = Some(public_key_bytes);
        Ok(projected)
    }

    fn try_new_stream_token_signer(
        handle: impl Into<String>,
        public_key: [u8; 32],
        revision: u64,
        policy_digest: [u8; 32],
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::StreamTokenSigner;
        if public_key == [0; 32] || iroha_crypto::ed25519_parse_public_key(&public_key).is_err() {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let qualification = iroha_torii::sorafs::StreamTokenRuntimeSignerQualificationV1::new(
            revision,
            policy_digest,
        );
        qualification
            .validate()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let mut projected = Self::try_new(
            slot,
            handle,
            Some(qualification.revision()),
            Some(qualification.policy_digest()),
        )?;
        projected.stream_token_signer_public_key = Some(public_key);
        Ok(projected)
    }

    fn try_new_stream_token_gateway_admission(
        handle: impl Into<String>,
        qualification: iroha_torii::sorafs::StreamTokenGatewayAdmissionQualificationV1,
        max_pending: u32,
        max_tracked_tokens: u32,
        reconcile_max_items: u32,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::StreamTokenGatewayAdmission;
        qualification
            .validate()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if max_pending != qualification.max_pending
            || max_tracked_tokens != qualification.max_tracked_tokens
            || max_pending == 0
            || max_pending > 1_000_000
            || max_tracked_tokens == 0
            || max_tracked_tokens > 1_000_000
            || reconcile_max_items == 0
            || reconcile_max_items
                > iroha_torii::sorafs::STREAM_TOKEN_GATEWAY_RECONCILE_MAX_ITEMS_V1
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            handle,
            Some(qualification.revision),
            Some(qualification.policy_digest),
        )?;
        projected.stream_token_gateway_admission_qualification = Some(qualification);
        projected.stream_token_gateway_admission_max_pending = Some(max_pending);
        projected.stream_token_gateway_admission_max_tracked_tokens = Some(max_tracked_tokens);
        projected.stream_token_gateway_admission_reconcile_max_items = Some(reconcile_max_items);
        Ok(projected)
    }

    fn try_new_moderation_checkpoint_store(
        moderation: &iroha_config::parameters::actual::SorafsModerationOrchestrator,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::ModerationCheckpointStore;
        if moderation.checkpoint_max_bytes.0 == 0 {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            moderation.checkpoint_store_handle.clone(),
            Some(moderation.checkpoint_store_revision),
            Some(moderation.checkpoint_store_policy_digest),
        )?;
        projected.moderation_checkpoint_max_bytes = Some(moderation.checkpoint_max_bytes.0);
        Ok(projected)
    }

    fn try_new_pop_credential_registry(
        pop: &iroha_config::parameters::actual::SorafsPopCredentialService,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::PopCredentialProviderRegistry;
        let canonical_issuer_id = !pop.issuer_id.is_empty()
            && pop.issuer_id.len()
                <= sorafs_manifest::pop_credentials::POP_IDENTITY_TEXT_MAX_BYTES_V1
            && pop.issuer_id.trim() == pop.issuer_id
            && !pop.issuer_id.chars().any(char::is_control);
        if pop.issuer_policy_digest == [0; 32]
            || !canonical_issuer_id
            || !is_production_runtime_handle(&pop.issuer_hsm_key_id)
            || !is_production_runtime_handle(&pop.enrollment_recipient_key_id)
            || !is_production_runtime_handle(&pop.wallet_wrapping_key_id)
            || pop.enrollment_recipient_public_key_digest == [0; 32]
            || pop.issuer_public_key == [0; 32]
            || iroha_crypto::ed25519_parse_public_key(&pop.issuer_public_key).is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            pop.runtime_provider_registry_handle.clone(),
            Some(pop.runtime_provider_registry_revision),
            Some(pop.runtime_provider_registry_policy_digest),
        )?;
        projected.pop_credential_runtime_binding = Some(PopCredentialRuntimeBindingV1 {
            issuer_policy_digest: pop.issuer_policy_digest,
            issuer_id: pop.issuer_id.clone(),
            issuer_hsm_key_id: pop.issuer_hsm_key_id.clone(),
            issuer_public_key: pop.issuer_public_key,
            enrollment_recipient_key_id: pop.enrollment_recipient_key_id.clone(),
            enrollment_recipient_public_key_digest: pop.enrollment_recipient_public_key_digest,
            wallet_wrapping_key_id: pop.wallet_wrapping_key_id.clone(),
        });
        Ok(projected)
    }

    fn try_new_appeal_finance_signer(
        binding: &iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::AppealFinanceTransactionSigner;
        if !matches!(
            binding.public_key.try_algorithm(),
            Ok(iroha_crypto::Algorithm::Ed25519)
        ) || iroha_data_model::account::AccountId::new(binding.public_key.clone())
            != binding.authority
            || binding.valid_from_block_height == 0
            || binding
                .revoked_at_block_height
                .is_some_and(|height| height <= binding.valid_from_block_height)
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            binding.handle.clone(),
            Some(binding.revision),
            Some(binding.policy_digest),
        )?;
        projected.appeal_finance_signer_binding = Some(binding.clone());
        Ok(projected)
    }

    fn try_new_appeal_finance_checkpoint(
        binding: &iroha_config::parameters::actual::SorafsAppealFinanceCheckpointBinding,
        checkpoint_max_bytes: u64,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::AppealFinanceCheckpoint;
        if !matches!(
            binding.public_key.try_algorithm(),
            Ok(iroha_crypto::Algorithm::Ed25519)
        ) || checkpoint_max_bytes == 0
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            binding.handle.clone(),
            Some(binding.revision),
            Some(binding.policy_digest),
        )?;
        projected.appeal_finance_checkpoint_binding = Some(binding.clone());
        projected.appeal_finance_checkpoint_max_bytes = Some(checkpoint_max_bytes);
        Ok(projected)
    }

    fn try_new_potr_signer(
        slot: IrohaRuntimeProviderSlotV1,
        runtime: &iroha_config::parameters::actual::SorafsPotrRuntimeBinding,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let signer = match slot {
            IrohaRuntimeProviderSlotV1::PotrGatewaySigner => &runtime.gateway_signer,
            IrohaRuntimeProviderSlotV1::PotrProviderSigner => &runtime.provider_signer,
            _ => return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot)),
        };
        let qualification = iroha_torii::sorafs::PotrRuntimeProviderQualificationV1::new(
            signer.revision,
            signer.policy_digest,
        );
        iroha_torii::sorafs::PotrRuntimeProviderBindingV1::try_new(
            signer.handle.clone(),
            signer.signer_id,
            qualification,
        )
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        iroha_torii::sorafs::PotrRuntimeReaderBindingsV1::try_new(
            runtime.reader_id,
            runtime.source_id,
            runtime.resolver_id,
        )
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let admission = &runtime.baseline_admission_policy;
        let admission = sorafs_node::PotrAdmissionPolicyBindingV1 {
            provider_id: admission.provider_id,
            policy_identity: admission.policy_identity,
            policy_digest: admission.policy_digest,
            policy_sequence: admission.policy_sequence,
            finalized_height: admission.finalized_height,
            finalized_block_hash: admission.finalized_block_hash,
            admission_envelope_digest: admission.admission_envelope_digest,
        };
        admission
            .validate()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if runtime.gateway_signer.handle == runtime.provider_signer.handle
            || runtime.gateway_signer.signer_id == runtime.provider_signer.signer_id
            || runtime.gateway_public_key == [0; 32]
            || iroha_crypto::ed25519_parse_public_key(&runtime.gateway_public_key).is_err()
            || runtime.provider_signer.revision != admission.policy_sequence
            || runtime.provider_signer.policy_digest != admission.policy_digest
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            signer.handle.clone(),
            Some(signer.revision),
            Some(signer.policy_digest),
        )?;
        projected.potr_runtime_binding = Some(runtime.clone());
        Ok(projected)
    }

    fn try_new_governance_request_auth(
        slot: IrohaRuntimeProviderSlotV1,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        public_key: [u8; 32],
        max_body_bytes: u64,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        if !matches!(
            slot,
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
        ) || public_key == [0; 32]
            || max_body_bytes == 0
            || iroha_crypto::ed25519_parse_public_key(&public_key).is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(slot, handle, Some(revision), Some(policy_digest))?;
        projected.governance_request_auth_public_key = Some(public_key);
        projected.governance_request_auth_max_body_bytes = Some(max_body_bytes);
        Ok(projected)
    }

    fn try_new_evidence_viewer_webauthn(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerWebAuthn;
        if viewer.webauthn_rp_id.is_empty()
            || viewer.webauthn_rp_id.len() > 253
            || viewer.webauthn_rp_id.as_bytes().contains(&0)
            || viewer.webauthn_allowed_origins.is_empty()
            || viewer.webauthn_allowed_origins.len() > 16
            || viewer.webauthn_allowed_origins.iter().any(|origin| {
                origin.is_empty() || origin.len() > 512 || origin.as_bytes().contains(&0)
            })
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let challenge_ttl_ms = u64::try_from(viewer.challenge_ttl.as_millis())
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if challenge_ttl_ms == 0 {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut origins = viewer.webauthn_allowed_origins.clone();
        origins.sort();
        origins.dedup();
        if origins != viewer.webauthn_allowed_origins {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.webauthn_handle.clone(),
            Some(viewer.webauthn_revision),
            Some(viewer.webauthn_policy_digest),
        )?;
        projected.evidence_viewer_webauthn_binding = Some(EvidenceViewerWebAuthnBindingV1 {
            rp_id: viewer.webauthn_rp_id.clone(),
            allowed_origins: viewer.webauthn_allowed_origins.clone(),
            challenge_ttl_ms,
        });
        Ok(projected)
    }

    fn try_new_evidence_viewer_grants(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerGrantAuthority;
        let grant_ttl_ms = u64::try_from(viewer.grant_ttl.as_millis())
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if grant_ttl_ms == 0 {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.grant_handle.clone(),
            Some(viewer.grant_revision),
            Some(viewer.grant_policy_digest),
        )?;
        projected.evidence_viewer_grant_ttl_ms = Some(grant_ttl_ms);
        Ok(projected)
    }

    fn try_new_evidence_viewer_receipt_signer(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerReceiptSigner;
        if viewer.receipt_signer_public_key == [0; 32]
            || iroha_crypto::PublicKey::from_bytes(
                iroha_crypto::Algorithm::Ed25519,
                &viewer.receipt_signer_public_key,
            )
            .is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.receipt_signer_handle.clone(),
            Some(viewer.receipt_signer_revision),
            Some(viewer.receipt_signer_policy_digest),
        )?;
        projected.evidence_viewer_receipt_signer_public_key =
            Some(viewer.receipt_signer_public_key);
        Ok(projected)
    }

    fn try_new_evidence_viewer_checkpoint_store(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerCheckpointStore;
        let checkpoint_max_bytes = viewer.checkpoint_max_bytes.0;
        if checkpoint_max_bytes == 0
            || checkpoint_max_bytes
                > sorafs_node::evidence_viewer::EVIDENCE_VIEWER_MAX_CHECKPOINT_BYTES_V1
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.checkpoint_store_handle.clone(),
            Some(viewer.checkpoint_store_revision),
            Some(viewer.checkpoint_store_policy_digest),
        )?;
        projected.evidence_viewer_checkpoint_max_bytes = Some(checkpoint_max_bytes);
        Ok(projected)
    }

    fn try_new_evidence_viewer_archive(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerCompactionArchive;
        let archive_max_bytes = viewer
            .checkpoint_max_bytes
            .0
            .checked_add(16 * 1024)
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if viewer.compaction_archive_id == [0; 32]
            || viewer.compaction_archive_public_key == [0; 32]
            || viewer.checkpoint_max_bytes.0 == 0
            || viewer.checkpoint_max_bytes.0
                > sorafs_node::evidence_viewer::EVIDENCE_VIEWER_MAX_CHECKPOINT_BYTES_V1
            || iroha_crypto::PublicKey::from_bytes(
                iroha_crypto::Algorithm::Ed25519,
                &viewer.compaction_archive_public_key,
            )
            .is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.compaction_archive_handle.clone(),
            Some(viewer.compaction_archive_revision),
            Some(viewer.compaction_archive_policy_digest),
        )?;
        projected.evidence_viewer_archive_id = Some(viewer.compaction_archive_id);
        projected.evidence_viewer_archive_public_key = Some(viewer.compaction_archive_public_key);
        projected.evidence_viewer_archive_max_bytes = Some(archive_max_bytes);
        Ok(projected)
    }

    fn try_new_evidence_viewer_transparency_publisher(
        viewer: &iroha_config::parameters::actual::SorafsEvidenceViewer,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::EvidenceViewerTransparencyPublisher;
        if viewer.transparency_publisher_public_key == [0; 32]
            || iroha_crypto::PublicKey::from_bytes(
                iroha_crypto::Algorithm::Ed25519,
                &viewer.transparency_publisher_public_key,
            )
            .is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            viewer.transparency_publisher_handle.clone(),
            Some(viewer.transparency_publisher_revision),
            Some(viewer.transparency_publisher_policy_digest),
        )?;
        projected.evidence_viewer_transparency_publisher_public_key =
            Some(viewer.transparency_publisher_public_key);
        Ok(projected)
    }

    fn try_new_por_replay_archive(
        archive: &iroha_config::parameters::actual::SorafsPorReplayArchive,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive;
        let binding = sorafs_node::PorFinalizedReplayArchiveBindingV1::try_new(
            archive.archive_id,
            archive.revision,
            archive.policy_digest,
            archive.signing_public_key,
        )
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        sorafs_node::PorFinalizedReplayArchiveProofBoundsV1::try_new(
            archive.max_successor_receipts,
            archive.max_successor_proof_bytes,
        )
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if archive.max_successor_receipts
            > iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::
                MAX_SUCCESSOR_RECEIPTS_LIMIT
            || archive.max_successor_proof_bytes
                > iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::
                    MAX_SUCCESSOR_PROOF_BYTES_LIMIT
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            archive.handle.clone(),
            Some(archive.revision),
            Some(archive.policy_digest),
        )?;
        projected.por_replay_archive_binding = Some(binding);
        projected.por_replay_archive_proof_limits = Some(PorReplayArchiveProofLimitsV1 {
            max_successor_receipts: archive.max_successor_receipts,
            max_successor_proof_bytes: archive.max_successor_proof_bytes,
        });
        Ok(projected)
    }

    fn try_new_provider_ingest_source(
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        limits: ProviderIngestSourceLimitsV1,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::ProviderIngestAuthenticatedSource;
        if limits.operation_timeout_ms == 0
            || limits.max_content_bytes == 0
            || limits.max_source_providers == 0
            || limits.max_concurrent_streams == 0
            || limits.max_concurrent_streams > MAX_PROVIDER_INGEST_SOURCE_STREAMS_V1
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(slot, handle, Some(revision), Some(policy_digest))?;
        projected.provider_ingest_source_limits = Some(limits);
        Ok(projected)
    }

    fn try_new_native_signer(
        slot: IrohaRuntimeProviderSlotV1,
        binding: iroha_torii::SorafsNativeTransactionSignerBindingV1,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        if native_signer_role_for_slot(slot) != Some(binding.role()) {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(
            slot,
            binding.handle(),
            Some(binding.qualification().revision()),
            Some(binding.qualification().policy_digest()),
        )?;
        projected.native_signer_binding = Some(binding);
        Ok(projected)
    }

    fn try_new_soracloud_runtime_signer(
        binding: &iroha_config::parameters::actual::SoracloudRuntimeMutationSignerBinding,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::SoracloudRuntimeMutationSigner;
        let exact =
            crate::soracloud_runtime_signer::SoracloudRuntimeSignerBindingV1::try_from_config(
                binding,
            )
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let mut projected = Self::try_new(
            slot,
            exact.handle(),
            Some(exact.qualification().revision()),
            Some(exact.qualification().policy_digest()),
        )?;
        projected.soracloud_runtime_signer_binding = Some(exact);
        Ok(projected)
    }

    fn try_new_soracloud_hf_credential_provider(
        binding: &iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::SoracloudHfInferenceCredentialProvider;
        let exact =
            crate::soracloud_hf_credential::SoracloudHfCredentialProviderBindingV1::try_from_config(
                binding,
            )
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        Self::try_new(
            slot,
            exact.handle(),
            Some(exact.qualification().revision()),
            Some(exact.qualification().policy_digest()),
        )
    }

    fn try_new_provider_ingest_signer(
        slot: IrohaRuntimeProviderSlotV1,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        signer_binding: sorafs_node::ProviderIngestCompletionSignerBindingV1,
        max_signed_transaction_bytes: u64,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        if !matches!(
            slot,
            IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSignerResolver
                | IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSigner
        ) || signer_binding.validate().is_err()
            || max_signed_transaction_bytes
                < provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN
            || max_signed_transaction_bytes
                > provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(slot, handle, Some(revision), Some(policy_digest))?;
        projected.provider_ingest_signer_binding = Some(signer_binding);
        projected.provider_ingest_max_signed_transaction_bytes = Some(max_signed_transaction_bytes);
        Ok(projected)
    }

    fn try_new_provider_ingest_checkpoint(
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        checkpoint_max_bytes: u64,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let slot = IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore;
        if checkpoint_max_bytes == 0
            || checkpoint_max_bytes > provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let mut projected = Self::try_new(slot, handle, Some(revision), Some(policy_digest))?;
        projected.provider_ingest_checkpoint_max_bytes = Some(checkpoint_max_bytes);
        Ok(projected)
    }

    /// Return the provider role.
    #[must_use]
    pub const fn slot(&self) -> IrohaRuntimeProviderSlotV1 {
        self.slot
    }

    /// Return the stable non-secret provider handle.
    #[must_use]
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Return the exact configured adapter/public-policy revision, when that
    /// service's V1 configuration defines one.
    #[must_use]
    pub const fn revision(&self) -> Option<u64> {
        self.revision
    }

    /// Return the exact configured public-policy digest, when that service's
    /// V1 configuration defines one.
    #[must_use]
    pub const fn policy_digest(&self) -> Option<[u8; 32]> {
        self.policy_digest
    }

    /// Return the exact configured stream-token Ed25519 verification key.
    #[must_use]
    pub const fn stream_token_signer_public_key(&self) -> Option<[u8; 32]> {
        self.stream_token_signer_public_key
    }

    /// Return the exact public gateway-admission qualification.
    #[must_use]
    pub const fn stream_token_gateway_admission_qualification(
        &self,
    ) -> Option<iroha_torii::sorafs::StreamTokenGatewayAdmissionQualificationV1> {
        self.stream_token_gateway_admission_qualification
    }

    /// Return the exact external pending-row bound.
    #[must_use]
    pub const fn stream_token_gateway_admission_max_pending(&self) -> Option<u32> {
        self.stream_token_gateway_admission_max_pending
    }

    /// Return the exact external active-token bound.
    #[must_use]
    pub const fn stream_token_gateway_admission_max_tracked_tokens(&self) -> Option<u32> {
        self.stream_token_gateway_admission_max_tracked_tokens
    }

    /// Return the exact callback reconciliation batch bound.
    #[must_use]
    pub const fn stream_token_gateway_admission_reconcile_max_items(&self) -> Option<u32> {
        self.stream_token_gateway_admission_reconcile_max_items
    }

    /// Return the exact configured appeal-finance transaction-signer binding.
    pub(crate) const fn appeal_finance_signer_binding(
        &self,
    ) -> Option<&iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding> {
        self.appeal_finance_signer_binding.as_ref()
    }

    /// Return the exact configured appeal-finance checkpoint binding.
    pub(crate) const fn appeal_finance_checkpoint_binding(
        &self,
    ) -> Option<&iroha_config::parameters::actual::SorafsAppealFinanceCheckpointBinding> {
        self.appeal_finance_checkpoint_binding.as_ref()
    }

    /// Return the configured appeal-finance canonical checkpoint byte bound.
    pub(crate) const fn appeal_finance_checkpoint_max_bytes(&self) -> Option<u64> {
        self.appeal_finance_checkpoint_max_bytes
    }

    /// Return the complete public PoTR signer, reader, and finalized-policy pins.
    pub(crate) const fn potr_runtime_binding(
        &self,
    ) -> Option<&iroha_config::parameters::actual::SorafsPotrRuntimeBinding> {
        self.potr_runtime_binding.as_ref()
    }

    /// Return the exact public PoP provider-registry resolution inputs.
    pub(crate) const fn pop_credential_runtime_binding(
        &self,
    ) -> Option<&PopCredentialRuntimeBindingV1> {
        self.pop_credential_runtime_binding.as_ref()
    }

    /// Return the exact role-separated native transaction-signer binding when
    /// this request represents one of the four native signer roles.
    #[must_use]
    pub const fn native_signer_binding(
        &self,
    ) -> Option<&iroha_torii::SorafsNativeTransactionSignerBindingV1> {
        self.native_signer_binding.as_ref()
    }

    /// Return the configured native signer algorithm, when applicable.
    #[must_use]
    pub fn native_signer_algorithm(&self) -> Option<iroha_crypto::Algorithm> {
        self.native_signer_binding
            .as_ref()?
            .public_key()
            .try_algorithm()
            .ok()
    }

    /// Return the exact Soracloud runtime signer binding, when requested.
    #[must_use]
    pub const fn soracloud_runtime_signer_binding(
        &self,
    ) -> Option<&crate::soracloud_runtime_signer::SoracloudRuntimeSignerBindingV1> {
        self.soracloud_runtime_signer_binding.as_ref()
    }

    /// Return the exact governed provider-ingest completion-signer binding.
    pub(crate) fn provider_ingest_signer_binding(
        &self,
    ) -> Option<&sorafs_node::ProviderIngestCompletionSignerBindingV1> {
        self.provider_ingest_signer_binding.as_ref()
    }

    /// Return the configured authenticated-source deadline and resource bounds.
    pub(crate) const fn provider_ingest_source_limits(
        &self,
    ) -> Option<ProviderIngestSourceLimitsV1> {
        self.provider_ingest_source_limits
    }

    /// Return the configured provider-ingest sealed-checkpoint byte bound.
    pub(crate) const fn provider_ingest_checkpoint_max_bytes(&self) -> Option<u64> {
        self.provider_ingest_checkpoint_max_bytes
    }

    /// Return the configured canonical signed-completion-transaction byte bound.
    pub(crate) const fn provider_ingest_max_signed_transaction_bytes(&self) -> Option<u64> {
        self.provider_ingest_max_signed_transaction_bytes
    }

    /// Return the exact configured Governance DAG publisher peer identity.
    #[must_use]
    pub(crate) fn governance_dag_publisher_peer_id(&self) -> Option<&[u8]> {
        self.governance_dag_publisher_peer_id.as_deref()
    }

    /// Return the exact configured Governance DAG publisher verification key.
    #[must_use]
    pub(crate) const fn governance_dag_publisher_public_key(&self) -> Option<[u8; 32]> {
        self.governance_dag_publisher_public_key
    }

    /// Return the exact finalized-PoR archive identity and verification binding.
    #[must_use]
    pub const fn por_replay_archive_binding(
        &self,
    ) -> Option<sorafs_node::PorFinalizedReplayArchiveBindingV1> {
        self.por_replay_archive_binding
    }

    /// Return exact allocation bounds for authenticated lookup/readback proofs.
    #[must_use]
    pub(crate) const fn por_replay_archive_proof_limits(
        &self,
    ) -> Option<PorReplayArchiveProofLimitsV1> {
        self.por_replay_archive_proof_limits
    }

    /// Return the exact public WebAuthn RP/origin policy.
    pub(crate) const fn evidence_viewer_webauthn_binding(
        &self,
    ) -> Option<&EvidenceViewerWebAuthnBindingV1> {
        self.evidence_viewer_webauthn_binding.as_ref()
    }

    /// Return the maximum configured rotating-grant lifetime.
    pub(crate) const fn evidence_viewer_grant_ttl_ms(&self) -> Option<u64> {
        self.evidence_viewer_grant_ttl_ms
    }

    /// Return the exact governed Ed25519 receipt-verification key.
    pub(crate) const fn evidence_viewer_receipt_signer_public_key(&self) -> Option<[u8; 32]> {
        self.evidence_viewer_receipt_signer_public_key
    }

    /// Return the exact governed transparency-publisher verification key.
    pub(crate) const fn evidence_viewer_transparency_publisher_public_key(
        &self,
    ) -> Option<[u8; 32]> {
        self.evidence_viewer_transparency_publisher_public_key
    }

    /// Return the exact configured evidence-viewer checkpoint byte bound.
    pub(crate) const fn evidence_viewer_checkpoint_max_bytes(&self) -> Option<u64> {
        self.evidence_viewer_checkpoint_max_bytes
    }

    /// Return the configured moderation checkpoint byte bound.
    pub(crate) const fn moderation_checkpoint_max_bytes(&self) -> Option<u64> {
        self.moderation_checkpoint_max_bytes
    }

    /// Return the exact non-secret evidence-viewer archive namespace.
    #[must_use]
    pub const fn evidence_viewer_archive_id(&self) -> Option<[u8; 32]> {
        self.evidence_viewer_archive_id
    }

    /// Return the exact Ed25519 evidence-viewer archive verification key.
    #[must_use]
    pub const fn evidence_viewer_archive_public_key(&self) -> Option<[u8; 32]> {
        self.evidence_viewer_archive_public_key
    }

    /// Return the exact canonical compaction-artifact byte bound.
    pub(crate) const fn evidence_viewer_archive_max_bytes(&self) -> Option<u64> {
        self.evidence_viewer_archive_max_bytes
    }

    /// Return the exact Ed25519 key verifying Governance request-auth envelopes.
    #[must_use]
    pub const fn governance_request_auth_public_key(&self) -> Option<[u8; 32]> {
        self.governance_request_auth_public_key
    }

    /// Return the exact maximum request body bytes this authenticator may sign.
    #[must_use]
    pub const fn governance_request_auth_max_body_bytes(&self) -> Option<u64> {
        self.governance_request_auth_max_body_bytes
    }
}

const fn native_signer_role_for_slot(
    slot: IrohaRuntimeProviderSlotV1,
) -> Option<iroha_torii::SorafsNativeTransactionSignerRoleV1> {
    use iroha_torii::SorafsNativeTransactionSignerRoleV1 as Role;

    match slot {
        IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner => Some(Role::ProofOutcome),
        IrohaRuntimeProviderSlotV1::RepairTransactionSigner => Some(Role::Repair),
        IrohaRuntimeProviderSlotV1::ReserveTransactionSigner => Some(Role::Reserve),
        IrohaRuntimeProviderSlotV1::OrderbookTransactionSigner => Some(Role::Orderbook),
        _ => None,
    }
}

/// Sanitized, deterministically ordered provider requests for one node launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrohaRuntimeProviderBindingsV1 {
    chain_id: String,
    bindings: Vec<IrohaRuntimeProviderBindingV1>,
}

#[derive(Clone, Copy)]
struct GovernanceDagRequestAuthBindingProjectionV1<'a> {
    handle: &'a str,
    qualification: sorafs_node::GovernanceDagRuntimeProviderQualificationV1,
    public_key: [u8; 32],
}

#[derive(Clone, Copy)]
struct GovernanceDagServiceBindingProjectionV1<'a> {
    ipfs_authenticator: GovernanceDagRequestAuthBindingProjectionV1<'a>,
    head_authenticator: Option<GovernanceDagRequestAuthBindingProjectionV1<'a>>,
    request_auth_max_body_bytes: u64,
    checkpoint_store_handle: &'a str,
    checkpoint_store_qualification: sorafs_node::GovernanceDagRuntimeProviderQualificationV1,
}

impl IrohaRuntimeProviderBindingsV1 {
    /// Project only stable public provider identities from validated node
    /// configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if an in-memory `Config` was manually substituted
    /// after parsing with a noncanonical, zero-qualified, or test-marked
    /// binding.
    pub fn try_from_config(config: &Config) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let mut bindings = Vec::new();
        collect_configured_bindings(config, &mut bindings)?;

        bindings.sort_unstable_by(|left, right| {
            left.slot
                .cmp(&right.slot)
                .then_with(|| left.handle.cmp(&right.handle))
                .then_with(|| left.revision.cmp(&right.revision))
                .then_with(|| left.policy_digest.cmp(&right.policy_digest))
        });
        Ok(Self {
            chain_id: config.common.chain.to_string(),
            bindings,
        })
    }

    /// Project the exact public provider catalog requested by the standalone
    /// Governance DAG service.
    ///
    /// The standalone service does not execute producer signing. This catalog
    /// therefore contains only its IPFS authenticator, optional signed-head
    /// authenticator, and sealed checkpoint store.
    ///
    /// # Errors
    ///
    /// Returns an error when a service binding is incomplete, noncanonical,
    /// zero-qualified, test-marked, or carries an invalid Ed25519 public key or
    /// request-size bound.
    pub fn try_from_governance_dag_service(
        chain_id: &iroha_data_model::ChainId,
        service: &sorafs_node::GovernanceDagServiceRuntimeProviderBindingsV1,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let head_authenticator = match (
            service.head_authenticator_handle(),
            service.head_authenticator_qualification(),
            service.head_request_auth_public_key(),
        ) {
            (Some(handle), Some(qualification), Some(public_key)) => {
                Some(GovernanceDagRequestAuthBindingProjectionV1 {
                    handle,
                    qualification,
                    public_key,
                })
            }
            (None, None, None) => None,
            _ => {
                return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                    IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator,
                ));
            }
        };
        Self::try_from_governance_dag_service_projection(
            chain_id,
            GovernanceDagServiceBindingProjectionV1 {
                ipfs_authenticator: GovernanceDagRequestAuthBindingProjectionV1 {
                    handle: service.ipfs_authenticator_handle(),
                    qualification: service.ipfs_authenticator_qualification(),
                    public_key: service.ipfs_request_auth_public_key(),
                },
                head_authenticator,
                request_auth_max_body_bytes: service.request_auth_max_body_bytes(),
                checkpoint_store_handle: service.checkpoint_store_handle(),
                checkpoint_store_qualification: service.checkpoint_store_qualification(),
            },
        )
    }

    fn try_from_governance_dag_service_projection(
        chain_id: &iroha_data_model::ChainId,
        service: GovernanceDagServiceBindingProjectionV1<'_>,
    ) -> Result<Self, IrohaRuntimeProviderRegistryErrorV1> {
        let mut bindings = Vec::with_capacity(3);
        append_required_governance_request_auth_binding(
            &mut bindings,
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator,
            Some(service.ipfs_authenticator.handle),
            Some(service.ipfs_authenticator.qualification.revision),
            Some(service.ipfs_authenticator.qualification.policy_digest),
            Some(service.ipfs_authenticator.public_key),
            service.request_auth_max_body_bytes,
        )?;
        if let Some(head_authenticator) = service.head_authenticator {
            append_required_governance_request_auth_binding(
                &mut bindings,
                IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator,
                Some(head_authenticator.handle),
                Some(head_authenticator.qualification.revision),
                Some(head_authenticator.qualification.policy_digest),
                Some(head_authenticator.public_key),
                service.request_auth_max_body_bytes,
            )?;
        }
        append_required_governance_service_binding(
            &mut bindings,
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore,
            Some(service.checkpoint_store_handle),
            Some(service.checkpoint_store_qualification.revision),
            Some(service.checkpoint_store_qualification.policy_digest),
        )?;
        bindings.sort_unstable_by(|left, right| {
            left.slot
                .cmp(&right.slot)
                .then_with(|| left.handle.cmp(&right.handle))
                .then_with(|| left.revision.cmp(&right.revision))
                .then_with(|| left.policy_digest.cmp(&right.policy_digest))
        });
        Ok(Self {
            chain_id: chain_id.to_string(),
            bindings,
        })
    }

    /// Return the public chain identity associated with this resolution.
    #[must_use]
    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    /// Iterate over the stable, deterministically ordered provider requests.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &IrohaRuntimeProviderBindingV1> {
        self.bindings.iter()
    }

    /// Return whether the validated configuration requests no external
    /// runtime provider.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// Return the number of requested provider bindings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Construct an empty test catalog without loading daemon configuration.
    #[cfg(test)]
    pub(crate) fn empty_for_test(chain_id: impl Into<String>) -> Self {
        Self {
            chain_id: chain_id.into(),
            bindings: Vec::new(),
        }
    }

    /// Construct one exactly qualified test catalog.
    #[cfg(test)]
    pub(crate) fn qualified_for_test(
        chain_id: impl Into<String>,
        slot: IrohaRuntimeProviderSlotV1,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
    ) -> Self {
        Self {
            chain_id: chain_id.into(),
            bindings: vec![
                IrohaRuntimeProviderBindingV1::try_new(
                    slot,
                    handle,
                    Some(revision),
                    Some(policy_digest),
                )
                .expect("test binding must be production-shaped"),
            ],
        }
    }

    /// Construct one exactly qualified evidence-viewer transparency publisher
    /// test catalog.
    #[cfg(test)]
    pub(crate) fn qualified_evidence_viewer_transparency_publisher_for_test(
        chain_id: impl Into<String>,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        public_key: [u8; 32],
    ) -> Self {
        let mut binding = IrohaRuntimeProviderBindingV1::try_new(
            IrohaRuntimeProviderSlotV1::EvidenceViewerTransparencyPublisher,
            handle,
            Some(revision),
            Some(policy_digest),
        )
        .expect("test transparency-publisher binding must be production-shaped");
        binding.evidence_viewer_transparency_publisher_public_key = Some(public_key);
        Self {
            chain_id: chain_id.into(),
            bindings: vec![binding],
        }
    }

    /// Construct one exactly qualified Governance DAG request-auth test catalog.
    #[cfg(test)]
    pub(crate) fn qualified_governance_request_auth_for_test(
        chain_id: impl Into<String>,
        slot: IrohaRuntimeProviderSlotV1,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        public_key: [u8; 32],
        max_body_bytes: u64,
    ) -> Self {
        Self {
            chain_id: chain_id.into(),
            bindings: vec![
                IrohaRuntimeProviderBindingV1::try_new_governance_request_auth(
                    slot,
                    handle,
                    revision,
                    policy_digest,
                    public_key,
                    max_body_bytes,
                )
                .expect("test request-auth binding must be production-shaped"),
            ],
        }
    }

    /// Construct an exactly qualified native transaction-signer test catalog.
    #[cfg(test)]
    pub(crate) fn qualified_native_transaction_signers_for_test(
        chain_id: impl Into<String>,
        entries: impl IntoIterator<
            Item = (
                IrohaRuntimeProviderSlotV1,
                iroha_torii::SorafsNativeTransactionSignerBindingV1,
            ),
        >,
    ) -> Self {
        let mut bindings = entries
            .into_iter()
            .map(|(slot, binding)| {
                IrohaRuntimeProviderBindingV1::try_new_native_signer(slot, binding)
                    .expect("test native signer binding must be production-shaped")
            })
            .collect::<Vec<_>>();
        bindings.sort_unstable_by_key(IrohaRuntimeProviderBindingV1::slot);
        Self {
            chain_id: chain_id.into(),
            bindings,
        }
    }

    /// Construct one exactly qualified authenticated-source test catalog.
    #[cfg(test)]
    pub(crate) fn qualified_provider_ingest_source_for_test(
        chain_id: impl Into<String>,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
        limits: ProviderIngestSourceLimitsV1,
    ) -> Self {
        Self {
            chain_id: chain_id.into(),
            bindings: vec![
                IrohaRuntimeProviderBindingV1::try_new_provider_ingest_source(
                    handle,
                    revision,
                    policy_digest,
                    limits,
                )
                .expect("test source binding must be production-shaped"),
            ],
        }
    }
}

/// Payload-free failure returned by the deployment registry or launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IrohaRuntimeProviderRegistryErrorV1 {
    /// One configured binding was noncanonical, zero-qualified, or test-marked.
    InvalidBinding(IrohaRuntimeProviderSlotV1),
    /// At least one provider binding was configured but no registry was supplied.
    MissingRegistry,
    /// The deployment registry could not be reached or initialized.
    Unavailable,
    /// A configured or resolved binding has a different handle, policy, or role.
    BindingMismatch,
    /// A configured or resolved provider binding is stale or revoked.
    StaleOrRevoked,
    /// A test/development binding was presented to a production launch.
    TestProviderRejected,
    /// One or more configured provider bindings had no resolved dependency.
    IncompleteResolution,
    /// Dependencies were returned even though no provider binding was configured.
    UnexpectedProviders,
}

impl fmt::Display for IrohaRuntimeProviderRegistryErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidBinding(_) => "runtime-provider binding is invalid",
            Self::MissingRegistry => {
                "runtime-provider bindings are configured but no deployment registry was supplied"
            }
            Self::Unavailable => "deployment runtime-provider registry is unavailable",
            Self::BindingMismatch => "runtime-provider binding is substituted",
            Self::StaleOrRevoked => "runtime-provider binding is stale or revoked",
            Self::TestProviderRejected => "runtime-provider binding is test-marked",
            Self::IncompleteResolution => {
                "deployment runtime-provider registry returned an incomplete dependency set"
            }
            Self::UnexpectedProviders => {
                "deployment runtime-provider registry returned dependencies without configured bindings"
            }
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for IrohaRuntimeProviderRegistryErrorV1 {}

/// Deployment-owned factory for runtime-only daemon adapters.
///
/// Implementations should use the stable handles in `bindings` to locate
/// already-provisioned adapters whose credentials and private keys remain
/// inside the deployment runtime. This registry boundary validates only the
/// sanitized request/result shape. Service-owned constructors perform the
/// binding checks their public interfaces support; callers must not treat
/// successful registry resolution as independent provider attestation.
/// The launcher additionally wraps each configured native proof, repair,
/// reserve, and orderbook signer in Torii's immutable exact-binding facade
/// before forwarding the dependency set. The Soracloud mutation signer is
/// likewise bound to its exact authority and key plus an active, non-test
/// qualification before the runtime manager can start.
///
/// Governance DAG signers are independently cross-bound here to the configured
/// handle, qualification, publisher peer identity, and Ed25519 public key.
/// Stream-token signers are independently cross-bound here to the configured
/// handle, Ed25519 public key, adapter revision, and public-policy digest.
pub trait IrohaRuntimeProviderRegistryV1: Send + Sync {
    /// Resolve the complete dependency set for one standard daemon launch.
    ///
    /// # Errors
    ///
    /// Returns a payload-free error when the registry is unavailable or any
    /// requested provider is missing, substituted, stale, revoked, or
    /// test-marked.
    fn resolve(
        &self,
        bindings: &IrohaRuntimeProviderBindingsV1,
    ) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1>;
}

/// Resolve standard-launcher dependencies without exposing the full config to
/// the deployment registry.
///
/// # Errors
///
/// Returns a payload-free error when a configured binding is invalid, no
/// deployment registry is available, or the registry's resolution is not an
/// exact match for the sanitized binding catalog.
pub(crate) fn resolve_runtime_deps(
    config: &Config,
    registry: Option<&dyn IrohaRuntimeProviderRegistryV1>,
) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(config)?;
    resolve_runtime_deps_from_bindings(&bindings, registry)
}

pub(crate) fn resolve_runtime_deps_from_bindings(
    bindings: &IrohaRuntimeProviderBindingsV1,
    registry: Option<&dyn IrohaRuntimeProviderRegistryV1>,
) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
    validate_fenced_privacy_binding_pair(bindings)?;
    let Some(registry) = registry else {
        return if bindings.is_empty() {
            Ok(IrohaRuntimeDeps::default())
        } else {
            Err(IrohaRuntimeProviderRegistryErrorV1::MissingRegistry)
        };
    };

    let mut dependencies = registry.resolve(bindings)?;
    if has_unrequested_dependency(bindings, &dependencies) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders);
    }
    if bindings
        .iter()
        .any(|binding| !dependency_is_present(&dependencies, binding.slot()))
    {
        return Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution);
    }
    qualify_fenced_privacy_dependencies(bindings, &dependencies)?;
    qualify_governance_dag_signer_dependency(bindings, &dependencies)?;
    qualify_governance_request_auth_dependencies(bindings, &dependencies)?;
    stream_token_signer::qualify_dependency(bindings, &dependencies)?;
    stream_token_gateway::qualify_dependency(bindings, &dependencies)?;
    qualify_native_transaction_signers(bindings, &mut dependencies)?;
    qualify_soracloud_runtime_signer(bindings, &mut dependencies)?;
    qualify_soracloud_hf_credential_provider(bindings, &mut dependencies)?;
    qualify_moderation_checkpoint_dependency(bindings, &dependencies)?;
    qualify_provider_ingest_dependencies(bindings, &dependencies)?;
    qualify_reputation_journal_checkpoint_dependency(bindings, &dependencies)?;
    qualify_reputation_retention_dependency(bindings, &dependencies)?;
    qualify_por_replay_archive_dependency(bindings, &dependencies)?;
    qualify_evidence_viewer_archive_dependency(bindings, &dependencies)?;
    qualify_evidence_viewer_transparency_publisher_dependency(bindings, &dependencies)?;
    Ok(dependencies)
}

fn map_soracloud_runtime_signer_qualification_error(
    error: crate::soracloud_runtime_signer::SoracloudRuntimeSignerQualificationErrorV1,
) -> IrohaRuntimeProviderRegistryErrorV1 {
    use crate::soracloud_runtime_signer::SoracloudRuntimeSignerQualificationErrorV1 as Error;

    match error {
        Error::ProviderUnavailable => IrohaRuntimeProviderRegistryErrorV1::Unavailable,
        Error::InvalidProviderHandle | Error::TestProviderRejected => {
            IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected
        }
        Error::InvalidProviderQualification
        | Error::ProviderInactive
        | Error::RevisionMismatch
        | Error::PolicyDigestMismatch
        | Error::ProviderDrift => IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked,
        Error::UnsupportedProviderKeyAlgorithm
        | Error::HandleMismatch
        | Error::AuthorityMismatch
        | Error::PublicKeyMismatch
        | Error::ProviderAuthorityKeyMismatch => {
            IrohaRuntimeProviderRegistryErrorV1::BindingMismatch
        }
    }
}

fn qualify_moderation_checkpoint_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::ModerationCheckpointStore)
    else {
        return Ok(());
    };
    let store = dependencies
        .sorafs_moderation_checkpoint_store
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    let revision =
        expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let policy_digest =
        expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let qualification =
        sorafs_node::moderation_orchestrator::ModerationRuntimeProviderQualificationV1::new(
            revision,
            policy_digest,
        );
    sorafs_node::moderation_orchestrator::qualify_moderation_runtime_provider_v1(
        expected.handle(),
        qualification,
        store.as_ref(),
    )
    .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    let latest = store.load_latest().map_err(|error| match error {
        sorafs_node::moderation_orchestrator::ModerationCheckpointStoreExternalErrorV1::Unavailable => {
            IrohaRuntimeProviderRegistryErrorV1::Unavailable
        }
        sorafs_node::moderation_orchestrator::ModerationCheckpointStoreExternalErrorV1::Rejected
        | sorafs_node::moderation_orchestrator::ModerationCheckpointStoreExternalErrorV1::Ambiguous => {
            IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
        }
    })?;
    if let Some(record) = latest {
        let max_bytes = expected.moderation_checkpoint_max_bytes().ok_or(
            IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(expected.slot()),
        )?;
        let encoded = norito::to_bytes(&record)
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        if !record.has_valid_provider_envelope(expected.handle(), qualification, max_bytes)
            || encoded.len()
                > usize::try_from(max_bytes)
                    .unwrap_or(usize::MAX)
                    .saturating_add(4 * 1024)
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
        }
    }
    sorafs_node::moderation_orchestrator::revalidate_moderation_runtime_provider_v1(
        expected.handle(),
        qualification,
        store.as_ref(),
    )
    .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
}

fn qualify_soracloud_runtime_signer(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &mut IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let slot = IrohaRuntimeProviderSlotV1::SoracloudRuntimeMutationSigner;
    let Some(binding) = bindings.iter().find(|binding| binding.slot() == slot) else {
        return Ok(());
    };
    let exact = binding
        .soracloud_runtime_signer_binding()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
    let provider = dependencies
        .soracloud_runtime_mutation_signer
        .take()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    dependencies.soracloud_runtime_mutation_signer = Some(
        crate::soracloud_runtime_signer::qualify_soracloud_runtime_mutation_signer_v1(
            exact.clone(),
            provider,
        )
        .map_err(map_soracloud_runtime_signer_qualification_error)?,
    );
    Ok(())
}

fn map_soracloud_hf_credential_qualification_error(
    error: crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationErrorV1,
) -> IrohaRuntimeProviderRegistryErrorV1 {
    use crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationErrorV1 as Error;

    match error {
        Error::ProviderUnavailable => IrohaRuntimeProviderRegistryErrorV1::Unavailable,
        Error::InvalidProviderHandle | Error::TestProviderRejected => {
            IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected
        }
        Error::InvalidProviderQualification
        | Error::ProviderInactive
        | Error::RevisionMismatch
        | Error::PolicyDigestMismatch
        | Error::ProviderDrift => IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked,
        Error::HandleMismatch => IrohaRuntimeProviderRegistryErrorV1::BindingMismatch,
    }
}

fn qualify_soracloud_hf_credential_provider(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &mut IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let slot = IrohaRuntimeProviderSlotV1::SoracloudHfInferenceCredentialProvider;
    let Some(binding) = bindings.iter().find(|binding| binding.slot() == slot) else {
        return Ok(());
    };
    let exact = crate::soracloud_hf_credential::SoracloudHfCredentialProviderBindingV1::try_new(
        binding.handle(),
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1::new(
            binding
                .revision()
                .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?,
            binding
                .policy_digest()
                .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?,
            true,
            false,
        ),
    )
    .map_err(map_soracloud_hf_credential_qualification_error)?;
    let provider = dependencies
        .soracloud_hf_inference_credential_provider
        .take()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    dependencies.soracloud_hf_inference_credential_provider = Some(
        crate::soracloud_hf_credential::qualify_soracloud_hf_inference_credential_provider_v1(
            exact, provider,
        )
        .map_err(map_soracloud_hf_credential_qualification_error)?,
    );
    Ok(())
}

fn qualify_governance_dag_signer_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let slot = IrohaRuntimeProviderSlotV1::GovernanceDagSigner;
    let Some(expected) = bindings.iter().find(|binding| binding.slot() == slot) else {
        return Ok(());
    };
    let signer = dependencies
        .sorafs_governance_dag_signer
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    let expected_revision = expected
        .revision()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
    let expected_policy_digest = expected
        .policy_digest()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
    let expected_publisher_peer_id = expected
        .governance_dag_publisher_peer_id()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
    let expected_public_key = expected
        .governance_dag_publisher_public_key()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;

    let observe = || {
        let handle = signer.handle().to_owned();
        if !is_production_runtime_handle(&handle) {
            return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
        }
        let qualification = signer
            .qualification()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
        Ok((
            handle,
            qualification,
            signer.publisher_peer_id().to_vec(),
            signer.public_key(),
        ))
    };
    let first = observe()?;
    if first.0 != expected.handle()
        || first.2.as_slice() != expected_publisher_peer_id
        || first.3 != expected_public_key
    {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    if first.1.revision == 0
        || first.1.policy_digest == [0; 32]
        || first.1.revision != expected_revision
        || first.1.policy_digest != expected_policy_digest
    {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    let mut nonce = [0_u8; 32];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
    let challenge = governance_dag_signer_startup_challenge_v1(
        nonce,
        bindings.chain_id(),
        expected.handle(),
        expected_revision,
        expected_policy_digest,
        expected_publisher_peer_id,
        expected_public_key,
    )?;
    let signature_result = signer.sign(&challenge);
    let second = observe()?;
    if second != first {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    let signature_bytes =
        signature_result.map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
    let public_key =
        iroha_crypto::PublicKey::from_bytes(iroha_crypto::Algorithm::Ed25519, &expected_public_key)
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
    let signature = iroha_crypto::Signature::try_from_bytes(&signature_bytes)
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    signature
        .verify(&public_key, &challenge)
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    Ok(())
}

fn governance_dag_signer_startup_challenge_v1(
    nonce: [u8; 32],
    chain_id: &str,
    handle: &str,
    revision: u64,
    policy_digest: [u8; 32],
    publisher_peer_id: &[u8],
    public_key: [u8; 32],
) -> Result<[u8; 32], IrohaRuntimeProviderRegistryErrorV1> {
    let slot = IrohaRuntimeProviderSlotV1::GovernanceDagSigner;
    let mut hasher = blake3::Hasher::new();
    hasher.update(GOVERNANCE_DAG_SIGNER_STARTUP_CHALLENGE_DOMAIN_V1);
    hasher.update(&nonce);
    for component in [chain_id.as_bytes(), handle.as_bytes(), publisher_peer_id] {
        let length = u64::try_from(component.len())
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        hasher.update(&length.to_le_bytes());
        hasher.update(component);
    }
    hasher.update(&revision.to_le_bytes());
    hasher.update(&policy_digest);
    hasher.update(&public_key);
    Ok(*hasher.finalize().as_bytes())
}

fn qualify_governance_request_auth_dependencies(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    use IrohaRuntimeProviderSlotV1 as Slot;

    for (slot, authenticator) in [
        (
            Slot::GovernanceDagIpfsAuthenticator,
            dependencies
                .sorafs_governance_dag_ipfs_authenticator
                .as_ref(),
        ),
        (
            Slot::GovernanceDagHeadAuthenticator,
            dependencies
                .sorafs_governance_dag_head_authenticator
                .as_ref(),
        ),
    ] {
        let Some(expected) = bindings.iter().find(|binding| binding.slot() == slot) else {
            continue;
        };
        let authenticator =
            authenticator.ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
        if !is_production_runtime_handle(authenticator.handle()) {
            return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
        }
        let expected_revision = expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let expected_policy_digest = expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        let expected_public_key = expected
            .governance_request_auth_public_key()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))?;
        if expected
            .governance_request_auth_max_body_bytes()
            .is_none_or(|bound| bound == 0)
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot));
        }
        let observe = || {
            let qualification = authenticator
                .qualification()
                .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
            if authenticator.handle() != expected.handle()
                || authenticator.public_key() != expected_public_key
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            if qualification.revision != expected_revision
                || qualification.policy_digest != expected_policy_digest
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
            }
            Ok(qualification)
        };
        let first = observe()?;
        if observe()? != first {
            return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
        }
    }
    Ok(())
}

fn fenced_privacy_binding_pair(
    bindings: &IrohaRuntimeProviderBindingsV1,
) -> Result<
    Option<(
        &IrohaRuntimeProviderBindingV1,
        &IrohaRuntimeProviderBindingV1,
    )>,
    IrohaRuntimeProviderRegistryErrorV1,
> {
    let writer = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher);
    let reader = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader);
    match (writer, reader) {
        (None, None) => Ok(None),
        (Some(writer), Some(reader)) => Ok(Some((writer, reader))),
        (Some(_), None) | (None, Some(_)) => {
            Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
        }
    }
}

fn validate_fenced_privacy_binding_pair(
    bindings: &IrohaRuntimeProviderBindingsV1,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some((writer, reader)) = fenced_privacy_binding_pair(bindings)? else {
        return Ok(());
    };
    if writer.handle() != reader.handle()
        || writer.revision() != reader.revision()
        || writer.policy_digest() != reader.policy_digest()
    {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    Ok(())
}

fn validate_fenced_privacy_provider_observation(
    binding: &IrohaRuntimeProviderBindingV1,
    provider_handle: &str,
    qualification: Result<sorafs_node::GovernanceDagRuntimeProviderQualificationV1, String>,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    if !is_production_runtime_handle(provider_handle) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
    }
    if provider_handle != binding.handle() {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    let qualification =
        qualification.map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
    let expected_revision =
        binding
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                binding.slot(),
            ))?;
    let expected_policy_digest =
        binding
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                binding.slot(),
            ))?;
    if qualification.revision == 0
        || qualification.policy_digest == [0; 32]
        || qualification.revision != expected_revision
        || qualification.policy_digest != expected_policy_digest
    {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    Ok(())
}

fn qualify_fenced_privacy_dependencies(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some((writer_binding, reader_binding)) = fenced_privacy_binding_pair(bindings)? else {
        return Ok(());
    };
    let writer = dependencies
        .sorafs_fenced_transparency_publisher
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    validate_fenced_privacy_provider_observation(
        writer_binding,
        writer.handle(),
        writer.qualification(),
    )?;
    let reader = dependencies
        .sorafs_fenced_transparency_head_reader
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    validate_fenced_privacy_provider_observation(
        reader_binding,
        reader.handle(),
        reader.qualification(),
    )?;
    Ok(())
}

fn native_signer_binding_for_slot(
    bindings: &IrohaRuntimeProviderBindingsV1,
    slot: IrohaRuntimeProviderSlotV1,
) -> Result<
    Option<&iroha_torii::SorafsNativeTransactionSignerBindingV1>,
    IrohaRuntimeProviderRegistryErrorV1,
> {
    let Some(binding) = bindings.iter().find(|binding| binding.slot() == slot) else {
        return Ok(None);
    };
    binding
        .native_signer_binding()
        .map(Some)
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(slot))
}

fn map_native_signer_qualification_error(
    error: iroha_torii::SorafsNativeTransactionSignerQualificationErrorV1,
) -> IrohaRuntimeProviderRegistryErrorV1 {
    use iroha_torii::SorafsNativeTransactionSignerQualificationErrorV1 as Error;

    match error {
        Error::ProviderUnavailable => IrohaRuntimeProviderRegistryErrorV1::Unavailable,
        Error::InvalidProviderHandle => IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected,
        Error::InvalidProviderQualification
        | Error::RevisionMismatch
        | Error::PolicyDigestMismatch
        | Error::ProviderDrift => IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked,
        Error::BindingRoleMismatch
        | Error::ProviderRoleMismatch
        | Error::UnsupportedProviderKeyAlgorithm
        | Error::HandleMismatch
        | Error::AuthorityMismatch
        | Error::PublicKeyMismatch
        | Error::ProviderAuthorityKeyMismatch => {
            IrohaRuntimeProviderRegistryErrorV1::BindingMismatch
        }
    }
}

macro_rules! qualify_native_signer_dependency {
    ($bindings:expr, $dependencies:expr, $slot:expr, $field:ident, $qualifier:path) => {
        if let Some(binding) = native_signer_binding_for_slot($bindings, $slot)? {
            let provider = $dependencies
                .$field
                .take()
                .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
            $dependencies.$field = Some(
                $qualifier(binding.clone(), provider)
                    .map_err(map_native_signer_qualification_error)?,
            );
        }
    };
}

fn qualify_native_transaction_signers(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &mut IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    qualify_native_signer_dependency!(
        bindings,
        dependencies,
        IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
        sorafs_proof_outcome_signer,
        iroha_torii::qualify_sorafs_proof_outcome_transaction_signer_v1
    );
    qualify_native_signer_dependency!(
        bindings,
        dependencies,
        IrohaRuntimeProviderSlotV1::RepairTransactionSigner,
        sorafs_repair_transaction_signer,
        iroha_torii::qualify_sorafs_repair_transaction_signer_v1
    );
    qualify_native_signer_dependency!(
        bindings,
        dependencies,
        IrohaRuntimeProviderSlotV1::ReserveTransactionSigner,
        sorafs_reserve_transaction_signer,
        iroha_torii::qualify_sorafs_reserve_transaction_signer_v1
    );
    qualify_native_signer_dependency!(
        bindings,
        dependencies,
        IrohaRuntimeProviderSlotV1::OrderbookTransactionSigner,
        sorafs_orderbook_transaction_signer,
        iroha_torii::qualify_sorafs_orderbook_transaction_signer_v1
    );
    Ok(())
}

fn qualify_provider_ingest_dependencies(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    use IrohaRuntimeProviderSlotV1 as Slot;

    let binding = |slot| bindings.iter().find(|binding| binding.slot() == slot);
    if let Some(expected) = binding(Slot::ProviderIngestAuthenticatedSource) {
        let source = dependencies
            .sorafs_provider_ingest_authenticated_source
            .as_ref()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
        let limits = expected
            .provider_ingest_source_limits()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        let observe = || {
            let qualification = source.qualification().map_err(|error| match error {
                sorafs_node::ProviderIngestSourceFetchErrorV1::Unavailable => {
                    IrohaRuntimeProviderRegistryErrorV1::Unavailable
                }
                sorafs_node::ProviderIngestSourceFetchErrorV1::ContentRejected
                | sorafs_node::ProviderIngestSourceFetchErrorV1::Rejected => {
                    IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                }
            })?;
            if source.runtime_handle() != expected.handle()
                || expected.revision() != Some(qualification.revision)
                || expected.policy_digest() != Some(qualification.policy_digest)
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            let source_provider_ids = source.source_provider_ids();
            if source_provider_ids.len() < 2
                || source_provider_ids.len()
                    > usize::try_from(limits.max_source_providers)
                        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?
                || source_provider_ids
                    .iter()
                    .any(|provider_id| *provider_id == [0; 32])
                || source_provider_ids
                    .windows(2)
                    .any(|pair| pair[0] >= pair[1])
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            Ok(source_provider_ids.to_vec())
        };
        let before = observe()?;
        source.check_readiness().map_err(|error| match error {
            sorafs_node::ProviderIngestSourceFetchErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
            sorafs_node::ProviderIngestSourceFetchErrorV1::ContentRejected
            | sorafs_node::ProviderIngestSourceFetchErrorV1::Rejected => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
        })?;
        if observe()? != before {
            return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
        }
    }

    match (
        binding(Slot::ProviderIngestCompletionSignerResolver),
        binding(Slot::ProviderIngestCompletionSigner),
    ) {
        (None, None) => {}
        (Some(resolver_binding), Some(signer_binding)) => {
            let resolver = dependencies
                .sorafs_provider_ingest_signer_resolver
                .as_ref()
                .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
            let expected_signer = resolver_binding
                .provider_ingest_signer_binding()
                .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
            if signer_binding.provider_ingest_signer_binding() != Some(expected_signer) {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            let observe = || {
                let qualification = resolver.qualification().map_err(|error| match error {
                    sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Unavailable => {
                        IrohaRuntimeProviderRegistryErrorV1::Unavailable
                    }
                    sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Rejected => {
                        IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                    }
                })?;
                let actual_signer = resolver.signer_binding().map_err(|error| match error {
                    sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Unavailable => {
                        IrohaRuntimeProviderRegistryErrorV1::Unavailable
                    }
                    sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Rejected => {
                        IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                    }
                })?;
                if resolver.runtime_handle() != resolver_binding.handle()
                    || resolver_binding.revision() != Some(qualification.revision)
                    || resolver_binding.policy_digest() != Some(qualification.policy_digest)
                    || &actual_signer != expected_signer
                {
                    return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
                }
                Ok(())
            };
            observe()?;
            resolver.check_readiness().map_err(|error| match error {
                sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Unavailable => {
                    IrohaRuntimeProviderRegistryErrorV1::Unavailable
                }
                sorafs_node::ProviderIngestCompletionSignerResolverErrorV1::Rejected => {
                    IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                }
            })?;
            observe()?;
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution);
        }
    }

    if let Some(expected) = binding(Slot::ProviderIngestCheckpointStore) {
        let store = dependencies
            .sorafs_provider_ingest_checkpoint_runtime
            .as_ref()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
        let observe = || {
            let qualification = store.qualification().map_err(|error| match error {
                sorafs_node::ProviderIngestCheckpointExternalErrorV1::Unavailable => {
                    IrohaRuntimeProviderRegistryErrorV1::Unavailable
                }
                sorafs_node::ProviderIngestCheckpointExternalErrorV1::Rejected
                | sorafs_node::ProviderIngestCheckpointExternalErrorV1::Ambiguous => {
                    IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                }
            })?;
            if store.handle() != expected.handle()
                || expected.revision() != Some(qualification.revision)
                || expected.policy_digest() != Some(qualification.policy_digest)
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            Ok(())
        };
        observe()?;
        if let Some(record) = store.load_latest().map_err(|error| match error {
            sorafs_node::ProviderIngestCheckpointExternalErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
            sorafs_node::ProviderIngestCheckpointExternalErrorV1::Rejected
            | sorafs_node::ProviderIngestCheckpointExternalErrorV1::Ambiguous => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
        })? {
            record
                .validate(
                    expected
                        .provider_ingest_checkpoint_max_bytes()
                        .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?,
                )
                .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        }
        observe()?;
    }

    if let Some(expected) = binding(Slot::ProviderIngestRetentionAuthority) {
        let authority = dependencies
            .sorafs_provider_ingest_retention_authority
            .as_ref()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
        let expected_revision = expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        let expected_digest = expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        let observe = || {
            let qualification = authority.qualification().map_err(|error| match error {
                iroha_core::query::provider_ingest_finalized::
                    ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Unavailable => {
                        IrohaRuntimeProviderRegistryErrorV1::Unavailable
                    }
                iroha_core::query::provider_ingest_finalized::
                    ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected
                | iroha_core::query::provider_ingest_finalized::
                    ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Ambiguous => {
                        IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                    }
            })?;
            if authority.handle() != expected.handle()
                || qualification.revision() != expected_revision
                || qualification.policy_digest() != expected_digest
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
            Ok(qualification)
        };
        let expected_qualification = observe()?;
        let chain_id = bindings
            .chain_id()
            .parse::<iroha_data_model::ChainId>()
            .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
        if let Some(record) = authority.load_latest(&chain_id).map_err(|error| {
            match error {
            iroha_core::query::provider_ingest_finalized::
                ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Unavailable => {
                    IrohaRuntimeProviderRegistryErrorV1::Unavailable
                }
            iroha_core::query::provider_ingest_finalized::
                ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected
            | iroha_core::query::provider_ingest_finalized::
                ProviderIngestFinalizedArchiveRetentionAuthorityExternalErrorV1::Ambiguous => {
                    IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                }
        }
        })? {
            if record.authority_qualification() != expected_qualification
                || record.to_canonical_bytes().is_err()
            {
                return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
            }
        }
        observe()?;
    }
    Ok(())
}

fn qualify_reputation_retention_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings.iter().find(|binding| {
        binding.slot() == IrohaRuntimeProviderSlotV1::ReputationFinalizedArchiveRetentionAuthority
    }) else {
        return Ok(());
    };
    let authority = dependencies
        .sorafs_reputation_retention_authority
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    let expected_revision = expected
        .revision()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    let expected_digest = expected
        .policy_digest()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    let observe = || {
        let qualification = authority.qualification().map_err(|error| {
            match error {
            iroha_core::query::reputation_finalized::
                ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Unavailable => {
                    IrohaRuntimeProviderRegistryErrorV1::Unavailable
                }
            iroha_core::query::reputation_finalized::
                ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected
            | iroha_core::query::reputation_finalized::
                ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Ambiguous => {
                    IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
                }
        }
        })?;
        if authority.handle() != expected.handle()
            || qualification.revision() != expected_revision
            || qualification.policy_digest() != expected_digest
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
        }
        Ok(qualification)
    };
    let expected_qualification = observe()?;
    let chain_id = bindings
        .chain_id()
        .parse::<iroha_data_model::ChainId>()
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)?;
    if let Some(record) = authority.load_latest(&chain_id).map_err(|error| {
        match error {
        iroha_core::query::reputation_finalized::
            ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
        iroha_core::query::reputation_finalized::
            ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected
        | iroha_core::query::reputation_finalized::
            ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Ambiguous => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
    }
    })? {
        if record.authority_qualification() != expected_qualification
            || record.to_canonical_bytes().is_err()
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
        }
    }
    observe()?;
    Ok(())
}

fn qualify_reputation_journal_checkpoint_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::ReputationJournalCheckpoint)
    else {
        return Ok(());
    };
    let provider = dependencies
        .sorafs_reputation_journal_checkpoint_provider
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    if !is_production_runtime_handle(provider.handle()) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
    }
    if provider.handle() != expected.handle() {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    let expected_revision =
        expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let expected_policy_digest =
        expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    sorafs_node::reputation::runtime::ReputationJournalCheckpointSealingPolicyV1::try_new(
        expected.handle().to_owned(),
        expected_revision,
        expected_policy_digest,
    )
    .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(expected.slot()))?;
    let expected_qualification =
        sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1::new(
            expected_revision,
            expected_policy_digest,
        );
    let first = provider
        .qualification()
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
    if first != expected_qualification || provider.handle() != expected.handle() {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    let record = provider.load_latest().map_err(|error| match error {
        sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Unavailable => {
            IrohaRuntimeProviderRegistryErrorV1::Unavailable
        }
        sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Rejected
        | sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Ambiguous => {
            IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
        }
    })?;
    if record.is_some_and(|record| {
        record
            .to_canonical_bytes(
                sorafs_node::reputation::runtime::
                    REPUTATION_JOURNAL_PRODUCER_MAX_CHECKPOINT_BYTES_V1,
            )
            .is_err()
    }) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    let second = provider
        .qualification()
        .map_err(|_| IrohaRuntimeProviderRegistryErrorV1::Unavailable)?;
    if second != first || provider.handle() != expected.handle() {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    Ok(())
}

fn qualify_por_replay_archive_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::PorFinalizedReplayArchive)
    else {
        return Ok(());
    };
    let archive = dependencies
        .sorafs_por_finalized_replay_archive
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    if !is_production_runtime_handle(archive.runtime_handle()) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
    }
    if archive.runtime_handle() != expected.handle() {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    let expected_binding = expected.por_replay_archive_binding().ok_or(
        IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(expected.slot()),
    )?;
    let observe = || {
        archive.binding().map_err(|error| match error {
            sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
            sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Rejected => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
        })
    };
    let first = observe()?;
    if first != expected_binding {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    archive.check_readiness().map_err(|error| match error {
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Unavailable => {
            IrohaRuntimeProviderRegistryErrorV1::Unavailable
        }
        sorafs_node::PorFinalizedReplayArchiveExternalErrorV1::Rejected => {
            IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
        }
    })?;
    if observe()? != first {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    Ok(())
}

fn qualify_evidence_viewer_archive_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings.iter().find(|binding| {
        binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerCompactionArchive
    }) else {
        return Ok(());
    };
    let archive = dependencies
        .sorafs_evidence_viewer_compaction_archive
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    if !is_production_runtime_handle(archive.handle()) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
    }
    let expected_revision =
        expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let expected_policy_digest =
        expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let expected_archive_id = expected.evidence_viewer_archive_id().ok_or(
        IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(expected.slot()),
    )?;
    let expected_public_key = expected.evidence_viewer_archive_public_key().ok_or(
        IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(expected.slot()),
    )?;
    let observe = || {
        let qualification = archive.qualification().map_err(|error| match error {
            sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
            sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
        })?;
        if archive.handle() != expected.handle()
            || qualification.revision() != expected_revision
            || qualification.policy_digest() != expected_policy_digest
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
        }
        Ok(qualification)
    };
    let observe_identity = || {
        let qualification = observe()?;
        let identity = (archive.archive_id(), archive.signing_public_key());
        if observe()? != qualification {
            return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
        }
        Ok((qualification, identity))
    };
    let (first_qualification, first_identity) = observe_identity()?;
    if first_identity != (expected_archive_id, expected_public_key) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    if observe_identity()? != (first_qualification, first_identity) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    Ok(())
}

fn qualify_evidence_viewer_transparency_publisher_dependency(
    bindings: &IrohaRuntimeProviderBindingsV1,
    dependencies: &IrohaRuntimeDeps,
) -> Result<(), IrohaRuntimeProviderRegistryErrorV1> {
    let Some(expected) = bindings.iter().find(|binding| {
        binding.slot() == IrohaRuntimeProviderSlotV1::EvidenceViewerTransparencyPublisher
    }) else {
        return Ok(());
    };
    let publisher = dependencies
        .sorafs_evidence_viewer_transparency_publisher
        .as_ref()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)?;
    if !is_production_runtime_handle(publisher.handle()) {
        return Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected);
    }
    let expected_revision =
        expected
            .revision()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let expected_policy_digest =
        expected
            .policy_digest()
            .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                expected.slot(),
            ))?;
    let expected_public_key = expected
        .evidence_viewer_transparency_publisher_public_key()
        .ok_or(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            expected.slot(),
        ))?;
    let observe = || {
        let qualification = publisher.qualification().map_err(|error| match error {
            sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable => {
                IrohaRuntimeProviderRegistryErrorV1::Unavailable
            }
            sorafs_node::evidence_viewer::EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected => {
                IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked
            }
        })?;
        if publisher.handle() != expected.handle()
            || qualification.revision() != expected_revision
            || qualification.policy_digest() != expected_policy_digest
        {
            return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
        }
        Ok((qualification, publisher.public_key()))
    };
    let first = observe()?;
    if first.1 != expected_public_key {
        return Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch);
    }
    if observe()? != first {
        return Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
